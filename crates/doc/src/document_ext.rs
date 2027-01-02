use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use super::graphic_style::GraphicStyle;
use super::limits::MAX_NEXT_ID;
use super::records::{ImageBlob, SavedSelection, SavedView, Symbol};
use super::repeater_template::template_name_in;
use super::{
    Appearance, Arc, ChangedMasks, Document, EnvelopeKind, ImageObject, LiveShape, Node, NodeId, NodeKind, Point, SYMBOL_EXPORT_TYPE,
    SYMBOL_NINE_SLICE, SYMBOL_REGISTRATION, SymbolBoxes, SymbolExportType, SymbolNineSlice, SymbolOverride, SymbolRegistration, placed_document,
};

impl Document {
    /// The pixels image `im` shows: its own ([`ImageObject::pixels`]) or this document's.
    pub fn image_blob<'a>(&'a self, im: &'a ImageObject) -> Option<&'a ImageBlob> {
        im.pixels.as_deref().or_else(|| self.images.get(&im.key))
    }

    /// The process inks (C, M, Y, K, 0..1) spot plate `plate` of an image prints as in `cms`'s
    /// working CMYK when it has no plate of its own: those of the swatch of its ink, as
    /// [`Self::brush_plate`] converts it, or without one the equivalent its file gives.
    pub fn plate_equivalent(&self, plate: &crate::separated::InkPlate, cms: &vectorcraft_color::cms::Cms) -> [f32; 4] {
        use vectorcraft_color::Paint;
        let Some((color, spot)) = self.swatch(&plate.name).and_then(|w| Some((w.paint.color()?, w.spot))) else { return plate.cmyk };
        // The document's conversion separates a CMYK color again without Preserve Numbers.
        let fill = Paint::solid(self.linked_color(color, spot));
        let mut swatch = Node::path(crate::NodeId(0), Default::default(), Appearance::basic(fill, Paint::None, 0.0));
        if let Some(convert) = &self.brush_plate {
            convert.convert(&mut swatch);
        }
        let inks = swatch.appearance.fill_paint().color().map_or(plate.cmyk, |c| cms.to_cmyk(&c, cms.settings().intent));
        inks.map(|v| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 })
    }

    /// Take the pixels the images in `n` (its opacity masks' art included) hold themselves (art
    /// made outside a document) into [`Self::images`]: under the image's key, or a free one when
    /// the key shows other pixels.
    pub fn adopt_pixels(&mut self, n: &mut Node) {
        // Only what holds such pixels is copied out of the art it shares.
        let has_pixels = |n: &Node| matches!(&n.kind, NodeKind::Image(im) if im.pixels.is_some());
        let mut adopt = |n: &mut Node| {
            if let NodeKind::Image(im) = &mut n.kind {
                self.adopt_image_pixels(im);
            }
        };
        edit_node_where(n, &has_pixels, &mut adopt, &mut ChangedMasks::default());
    }

    pub(crate) fn adopt_image_pixels(&mut self, im: &mut ImageObject) {
        let Some(blob) = im.pixels.take() else { return };
        let mut key = im.key.clone();
        let mut i = 1;
        while self.images.get(&key).is_some_and(|b| b.bytes != blob.bytes) {
            i += 1;
            key = format!("{}-{i}", im.key);
        }
        self.images.entry(key.clone()).or_insert_with(|| (*blob).clone());
        im.key = key;
    }

    /// Saved selections as a file gives them, made safe to list and recall: at most
    /// [`SavedSelection::MAX`], each with a clean, unique name and naming objects this document
    /// has, each once. (An id it doesn't have would select whatever object takes that id later.)
    pub fn tidy_saved_selections(&mut self) {
        if self.saved_selections.is_empty() {
            return;
        }
        // A saved selection names objects; ruler guides are not among them.
        let mut ids = std::collections::HashSet::new();
        self.walk(|n| {
            if !n.is_ruler_guide() {
                ids.insert(n.id);
            }
        });
        let mut kept: Vec<SavedSelection> = vec![];
        for s in std::mem::take(&mut self.saved_selections) {
            if kept.len() >= SavedSelection::MAX {
                break;
            }
            let Some(name) = SavedSelection::clean_name(&s.name) else { continue };
            if kept.iter().any(|k| k.name == name) {
                continue;
            }
            let mut seen = std::collections::HashSet::new();
            let objects = s.objects.into_iter().filter(|id| ids.contains(id) && seen.insert(*id)).collect();
            kept.push(SavedSelection { name, objects });
        }
        self.saved_selections = kept.into();
    }

    /// Make saved selections, assets and variable bindings forget the objects that reading a file
    /// removed, by [`Document::limit_depth`] or [`Document::drop_beyond_canvas`].
    pub fn forget_removed_objects(&mut self) {
        self.tidy_saved_selections();
        self.prune_assets();
        self.prune_variable_bindings();
    }

    /// Saved views as a file gives them, made safe to list and go to: at most [`SavedView::MAX`],
    /// each with a clean, unique name, a finite centre and a finite, positive zoom (a rotation
    /// that isn't finite becomes 0°).
    pub fn tidy_views(&mut self) {
        if self.views.is_empty() {
            return;
        }
        let mut kept: Vec<SavedView> = vec![];
        for v in std::mem::take(&mut self.views) {
            if kept.len() >= SavedView::MAX {
                break;
            }
            let Some(name) = SavedView::clean_name(&v.name) else { continue };
            if !v.is_usable() || kept.iter().any(|k| k.name == name) {
                continue;
            }
            let rotation = if v.rotation.is_finite() { v.rotation } else { 0.0 };
            kept.push(SavedView { name, rotation, ..v });
        }
        self.views = kept;
    }

    /// The layers of the opacity mask and the pattern that are being edited, which are drawn apart from the
    /// page. Such a layer can be missing from the document.
    pub(crate) fn layers_edited_apart(&self) -> [Option<NodeId>; 2] {
        // Without its definition, a pattern is not drawn: its layer is one of the page then.
        let tile = self.pattern_edit.as_ref().filter(|pe| self.pattern(&pe.pattern).is_some());
        [self.mask_edit.map(|me| me.layer), tile.map(|pe| pe.layer)]
    }

    /// Is object `id` art of an opacity mask or a pattern that is being edited, which is drawn apart from
    /// the page?
    pub fn is_edited_apart(&self, id: NodeId) -> bool {
        let edited = self.layers_edited_apart();
        if edited == [None, None] {
            return false;
        }
        let apart = |layer: NodeId| edited.contains(&Some(layer));
        // The object is looked up only when such a layer is there.
        self.layers.iter().any(|l| apart(l.id)) && self.layer_of(id).is_some_and(apart)
    }

    /// Is the layer that holds object `id` in a page that is a knockout group ([`Self::is_edited_apart`])?
    pub fn in_knockout_page(&self, id: NodeId) -> bool {
        self.page_knockout && !self.is_edited_apart(id)
    }

    /// [`Self::in_knockout_page`] for the top-level layers of this document. It finds the edited layers
    /// once, for a caller that asks about each layer.
    pub fn layers_in_knockout_page(&self) -> impl Fn(NodeId) -> bool + use<> {
        let (knockout, edited) = (self.page_knockout, self.layers_edited_apart());
        move |layer| knockout && !edited.contains(&Some(layer))
    }

    /// Leave opacity-mask editing and symbol editing: drop the temporary editing layer, a working
    /// copy of art the mask or the symbol already holds (the engine syncs it after every edit). The
    /// layer is removed wherever it is, also as a sublayer of another layer; an id that names
    /// anything other than a layer is left alone. Ruler guides on the layer stay in the document
    /// ([`Self::remove_edit_layer`]).
    pub fn drop_edit_modes(&mut self) {
        let layers = [self.mask_edit.take().map(|me| me.layer), self.symbol_edit.take().map(|se| se.layer)];
        for id in layers.into_iter().flatten() {
            if self.node(id).is_some_and(Node::is_layer) {
                let _ = self.remove_edit_layer(id);
            }
        }
    }

    /// The document as saved and exported: without the opacity-mask or symbol editing layer.
    /// Borrowed when neither mode is on. (Pattern editing is saved: its tile layer holds unapplied
    /// edits.)
    pub fn without_edit_modes(&self) -> std::borrow::Cow<'_, Document> {
        if self.mask_edit.is_none() && self.symbol_edit.is_none() {
            return std::borrow::Cow::Borrowed(self);
        }
        let mut d = self.clone();
        d.drop_edit_modes();
        std::borrow::Cow::Owned(d)
    }

    /// The document for output that leaves template layers out: each template layer inside a layer,
    /// group, blend, envelope, repeat or Intertwine object with a visible fill, stroke or effect of its
    /// own, at any depth, is hidden and emptied, and has no appearance and opacity mask. A container's
    /// own fills, strokes and effects read the art of its sublayers, so this comes before they are
    /// evaluated. The art of an opacity mask is a tree of its own. The template layers in a symbol's
    /// art are emptied too when such an appearance reads the art through an instance
    /// ([`Self::appearance_symbols`]). In the art of a symbol with 9-slice guides, which cut the box of
    /// all of it, they are hidden only if they were before, and hold a guide path round the art they
    /// held, which counts as all of that art where the guides' box is measured
    /// ([`crate::NodeExtras::slicing_box`]) and where a repeat lays out its copies
    /// ([`crate::NodeExtras::laid_out_as`]). A symbol without guides keeps its template layers for the
    /// instances that no appearance reads when the box of one of them places other art
    /// ([`Self::with_read_symbols_apart`]). The emptied layers stay in their places. Borrowed when there
    /// are none. Other template layers keep their art, and one with an appearance of its own has the
    /// template layers inside it emptied in the same way.
    pub fn without_template_sublayers(&self) -> std::borrow::Cow<'_, Document> {
        use std::borrow::Cow;
        match self.with_read_symbols_apart() {
            Cow::Borrowed(_) => self.with_templates_emptied(false, false),
            Cow::Owned(apart) => {
                let emptied = match apart.with_templates_emptied(false, false) {
                    Cow::Owned(emptied) => Some(emptied),
                    Cow::Borrowed(_) => None,
                };
                Cow::Owned(emptied.unwrap_or(apart))
            }
        }
    }

    /// The document with a copy of each symbol that is shown both by instances whose art an appearance
    /// reads and by others whose boxes place the copies of a repeat, the steps of a blend or the art of
    /// an envelope, when [`Self::without_template_sublayers`] empties template layers in the art that is
    /// read: the instances that are read show the copy, and the box of the symbol stays as it is for the
    /// other instances. The copies come after the document's symbols, and template layers keep their
    /// art. Borrowed when there is no such symbol. The symbols with 9-slice guides, and those in their
    /// art, keep their boxes without a copy.
    pub fn with_read_symbols_apart(&self) -> std::borrow::Cow<'_, Document> {
        self.read_symbols_apart().map_or(std::borrow::Cow::Borrowed(self), |(apart, _)| std::borrow::Cow::Owned(apart))
    }

    /// The document that [`Self::with_read_symbols_apart`] gives and the names of the symbols it copied, by
    /// the names of the copies; `None` when no symbol needs a copy.
    pub fn read_symbols_apart(&self) -> Option<(Document, HashMap<String, String>)> {
        let (read, sliced) = self.appearance_symbols();
        if read.is_empty() {
            return None;
        }
        let first = self.layers.len();
        let symbol_of = |i: usize| i.checked_sub(first).and_then(|i| self.symbols.get(i)).map(|s| s.name.as_str());
        // The symbols that instances show unread, and those whose boxes place art there.
        let arts = self.arts_by_name();
        let mut found = vec![];
        for (i, root) in self.art_roots().enumerate() {
            if symbol_of(i).is_none() {
                symbols_unread_in(root, false, &mut found);
            }
        }
        let (mut unread, mut placing) = (HashSet::new(), HashSet::new());
        while let Some((name, places)) = found.pop() {
            let new = if places { placing.insert(name) } else { !placing.contains(name) && !unread.contains(name) };
            unread.insert(name);
            if new && let Some(art) = arts.get(name) {
                symbols_unread_in(art, places, &mut found);
            }
        }
        // An instance shows the first symbol of its name.
        let mut seen = HashSet::new();
        let shared: Vec<&Symbol> = self
            .symbols
            .iter()
            .filter(|s| {
                let name = s.name.as_str();
                seen.insert(name) && read.contains(name) && unread.contains(name) && !sliced.contains(name)
            })
            .collect();
        let mut apart: HashSet<&str> =
            shared.iter().filter(|s| placing.contains(s.name.as_str()) && emptied_when_read(&s.art)).map(|s| s.name.as_str()).collect();
        if apart.is_empty() {
            return None;
        }
        // A symbol that shows one of these shows the copy only where it is read itself.
        loop {
            let found = apart.len();
            for s in &shared {
                let mut shown = vec![];
                symbols_shown_in(&s.art, &mut shown);
                if shown.iter().any(|name| apart.contains(name)) {
                    apart.insert(&s.name);
                }
            }
            if apart.len() == found {
                break;
            }
        }
        let mut names = symbol_names(self);
        let mut copies: HashMap<&str, String> = HashMap::new();
        let mut d = self.clone();
        for s in shared.iter().filter(|s| apart.contains(s.name.as_str())) {
            let copy = free_name(format!("{} read", s.name), &mut names);
            d.copy_symbol_options(&s.name, &copy);
            copies.insert(&s.name, copy);
        }
        let inside = Reads { effect: true, ..Reads::default() };
        let mut masks = ChangedMasks::default();
        for (i, (root, whole)) in d.art_roots_mut().zip(self.art_roots()).enumerate() {
            let is_read = symbol_of(i).is_some_and(|name| read.contains(name) && !copies.contains_key(name));
            if let Some(new) = with_read_instances_apart(whole, if is_read { inside } else { Reads::default() }, &copies, self, &mut masks) {
                *root = new;
            }
        }
        for s in shared {
            if let Some(copy) = copies.get(s.name.as_str()) {
                let art = with_read_instances_apart(&s.art, inside, &copies, self, &mut masks).unwrap_or_else(|| s.art.clone());
                d.symbols.push(Symbol { name: copy.clone(), art, dynamic: s.dynamic });
            }
        }
        Some((d, copies.into_iter().map(|(name, copy)| (copy, name.to_owned())).collect()))
    }

    /// Give the symbol `copy` the Symbol Options and the size stored for the symbol `name`, but for its
    /// 9-slice guides.
    fn copy_symbol_options(&mut self, name: &str, copy: &str) {
        for key in [SYMBOL_REGISTRATION, SYMBOL_EXPORT_TYPE, crate::SYMBOL_PIXEL_ALIGNED, crate::SYMBOL_SIZES] {
            if let Some(options) = self.unknown.get_mut(key).and_then(|m| m.as_object_mut())
                && let Some(value) = options.get(name).cloned()
            {
                options.insert(copy.into(), value);
            }
        }
    }

    /// The art that the instances of each symbol name show: that of the first symbol of the name.
    fn arts_by_name(&self) -> HashMap<&str, &Node> {
        let mut arts: HashMap<&str, &Node> = HashMap::new();
        for s in &self.symbols {
            arts.entry(s.name.as_str()).or_insert(&s.art);
        }
        arts
    }

    /// The document with every template layer hidden and emptied, whether or not a layer or group
    /// that holds it has an appearance, as [`Self::without_template_sublayers`] empties them. A blend,
    /// envelope or repeat that holds other art too is as that document has it, since the boxes of all
    /// its objects place what it draws. Other emptied layers hold no guide path, also in the art of a
    /// symbol with 9-slice guides. For a caller that measures or counts the art, where no writer skips
    /// the template layers.
    pub fn without_template_layers(&self) -> std::borrow::Cow<'_, Document> {
        self.with_templates_emptied(true, false)
    }

    /// [`Self::without_template_layers`] for a caller that writes or draws the art: in the art of a
    /// symbol whose box decides where other art is drawn ([`Self::symbols_that_place`]), the emptied
    /// layers hold a guide path that keeps the box, as [`Self::without_template_sublayers`] leaves it in
    /// a symbol with 9-slice guides.
    pub fn without_template_layers_for_output(&self) -> std::borrow::Cow<'_, Document> {
        self.with_templates_emptied(true, true)
    }

    /// `all`: every template layer is to be emptied. `keeps_boxes`: those in the art of a symbol whose
    /// box decides where other art is drawn hold a guide path for `all` too.
    fn with_templates_emptied(&self, all: bool, keeps_boxes: bool) -> std::borrow::Cow<'_, Document> {
        let (read, mut sliced) = self.appearance_symbols();
        if keeps_boxes {
            sliced.extend(self.symbols_that_place());
        }
        let boxes = self.symbol_boxes();
        let first = self.layers.len();
        let masks = EmptiedMasks::default();
        let emptied = |(i, n): (usize, &Arc<Node>)| {
            let symbol = i.checked_sub(first).and_then(|i| self.symbols.get(i)).map(|s| s.name.as_str());
            let is_in = |names: &HashSet<&str>| symbol.is_some_and(|name| names.contains(name));
            let sliced = is_in(&sliced).then_some(Sliced { boxes: &boxes, always: keeps_boxes });
            with_template_sublayers_emptied(n, is_in(&read), all, sliced, &masks)
        };
        let changed: Vec<Option<Arc<Node>>> = self.art_roots().enumerate().map(emptied).collect();
        if changed.iter().all(Option::is_none) {
            return std::borrow::Cow::Borrowed(self);
        }
        let mut d = self.clone();
        // The emptied layers count in the size that type gives a symbol in it.
        d.keep_inline_sizes_of(self);
        for (root, new) in d.art_roots_mut().zip(changed) {
            if let Some(new) = new {
                *root = new;
            }
        }
        std::borrow::Cow::Owned(d)
    }

    /// [`Self::art_bounds`] without the art of template layers ([`Self::without_template_layers`]) and
    /// without the instances of symbols that hold no other art, which draw nothing but have a box:
    /// where a picture that leaves template layers out is to fit. A clipping layer or group without
    /// other art, whose clipping path paints nothing, is left out too. An instance whose box places
    /// other art, and every instance of a symbol with 9-slice guides, is measured with the art that
    /// picture places by it ([`Self::with_placing_art_of`]).
    pub fn art_bounds_without_template_layers(&self) -> Option<craft_geom::Rect> {
        use std::borrow::Cow;
        // Emptied further, so that both have the same symbols.
        let drawn = self.without_template_sublayers();
        let d = drawn.without_template_layers();
        let (changed, painted): (Vec<Option<Arc<Node>>>, Vec<Symbol>) = {
            let symbols = d.symbol_boxes();
            let mut artless = ArtlessObjects::new(&symbols, &drawn);
            (d.art_roots().map(|n| artless.emptied(n, false, None)).collect(), artless.painted_symbols())
        };
        if matches!((&drawn, &d), (Cow::Borrowed(_), Cow::Borrowed(_))) && changed.iter().all(Option::is_none) {
            return self.art_bounds();
        }
        let mut d = d.into_owned();
        for (root, new) in d.art_roots_mut().zip(changed) {
            if let Some(new) = new {
                *root = new;
            }
        }
        d.symbols.extend(painted);
        d.with_placing_art_of(&drawn, true).art_bounds()
    }

    /// The document for measuring what a page without template layers paints: the layers of
    /// [`Self::without_template_layers`] with their artless objects emptied
    /// ([`Self::empty_artless_objects`]), and symbols whose undrawn objects are hidden
    /// ([`with_undrawn_objects_hidden`]). The guides of a symbol with 9-slice guides cut the box of
    /// all its art, hidden objects included, so its instances are placed as the page places them and
    /// measured by what they paint there. An instance whose own paint draws along a clipping path in an
    /// object that is hidden for the others shows a copy of the symbol that keeps the object
    /// ([`ArtlessObjects::show_copies_with_hidden_objects`]). An instance in a blend, envelope or
    /// repeat keeps the art that places it ([`Self::with_placing_art_of`]), and the inline graphics in
    /// type keep the sizes that lay out the type ([`Self::keep_inline_sizes_of`]).
    pub fn measuring_without_template_layers(&self) -> Document {
        // Emptied further, so that both have the same symbols.
        let drawn = self.without_template_sublayers();
        let bare = drawn.without_template_layers();
        let mut d = Document::clone(&drawn);
        d.keep_inline_sizes_of(&drawn);
        d.layers.clone_from(&bare.layers);
        bare.empty_artless_objects(&mut d.layers);
        let (symbols, mut known) = (bare.symbol_boxes(), HashMap::new());
        for ((symbol, whole), bare) in d.symbols.iter_mut().zip(&drawn.symbols).zip(&bare.symbols) {
            if let Some(art) = with_undrawn_objects_hidden(&symbols, &whole.art, &bare.art, false, None, &mut known) {
                symbol.art = art;
            }
        }
        ArtlessObjects::looking_in(&symbols, members_placed_alone, &drawn).show_copies_with_hidden_objects(&mut d, &drawn);
        d.with_placing_art_of(&drawn, false)
    }

    /// This document, which is `drawn` with more of the art in its layers and symbols emptied or
    /// hidden, with the symbols of `drawn` where their boxes decide where other art is drawn
    /// ([`Self::symbols_that_place`]). For `sliced`, a symbol with 9-slice guides gets its art back.
    /// An instance of any other symbol in a blend, envelope or repeat, or in the art of a symbol placed
    /// there, shows a copy of the symbol with that art and its guides, so the symbol's other instances
    /// keep the changed art.
    fn with_placing_art_of(mut self, drawn: &Document, sliced: bool) -> Document {
        let placing = drawn.symbols_that_place();
        let mut names = symbol_names(drawn);
        // The symbols after those of `drawn` are copies too ([`ArtlessObjects::painted_symbols`]).
        names.extend(self.symbols.iter().skip(drawn.symbols.len()).map(|s| s.name.clone()));
        let mut copies: std::collections::HashMap<&str, String> = std::collections::HashMap::new();
        let mut added = vec![];
        for symbol in &drawn.symbols {
            let name = symbol.name.as_str();
            // An instance shows the first symbol of its name.
            let guides = drawn.symbol_nine_slice(name);
            if !placing.contains(name) || copies.contains_key(name) || sliced && guides.is_some() {
                continue;
            }
            let copy = free_name(format!("{name} placed"), &mut names);
            if guides.is_some() {
                self.set_symbol_nine_slice(&copy, guides);
                self.copy_symbol_natural_size(drawn, name, &copy);
            }
            self.copy_kept_inline_size(drawn, name, &copy);
            copies.insert(name, copy.clone());
            added.push(Symbol { name: copy, ..symbol.clone() });
        }
        for (symbol, whole) in self.symbols.iter_mut().zip(&drawn.symbols) {
            if sliced && drawn.symbol_nine_slice(&whole.name).is_some() {
                symbol.art = whole.art.clone();
                show_placing_copies(&mut symbol.art, true, &copies, drawn);
            } else {
                show_placing_copies(&mut symbol.art, false, &copies, drawn);
            }
        }
        for symbol in self.symbols.iter_mut().skip(drawn.symbols.len()) {
            show_placing_copies(&mut symbol.art, false, &copies, drawn);
        }
        for symbol in &mut added {
            show_placing_copies(&mut symbol.art, true, &copies, drawn);
        }
        for layer in &mut self.layers {
            show_placing_copies(layer, false, &copies, drawn);
        }
        self.symbols.extend(added);
        self
    }

    /// The names of the symbols whose boxes decide where other art is drawn: those with 9-slice
    /// guides, those with an instance in a blend, envelope or repeat, and those with an instance in
    /// the art of one of these.
    fn symbols_that_place(&self) -> std::collections::HashSet<&str> {
        fn instances<'a>(n: &'a Node, places: bool, found: &mut Vec<&'a str>) {
            if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
                && places
            {
                found.push(symbol);
            }
            let places = places || places_by_boxes(n);
            for c in n.children().into_iter().flatten() {
                instances(c, places, found);
            }
        }
        let boxes = self.symbol_boxes();
        let mut found: Vec<&str> = self.symbols.iter().map(|s| s.name.as_str()).filter(|name| self.symbol_nine_slice(name).is_some()).collect();
        for root in self.art_roots() {
            instances(root, false, &mut found);
        }
        let mut names = std::collections::HashSet::new();
        while let Some(name) = found.pop() {
            if names.insert(name)
                && let Some(symbol) = boxes.symbol(name)
            {
                instances(&symbol.art, true, &mut found);
            }
        }
        names
    }

    /// Hide and empty the template layers in `layers` as [`Self::without_template_sublayers`] does.
    pub fn empty_template_sublayers(layers: &mut [Arc<Node>]) {
        let masks = EmptiedMasks::default();
        for layer in layers {
            if let Some(new) = with_template_sublayers_emptied(layer, false, false, None, &masks) {
                *layer = new;
            }
        }
    }

    /// `n` with every template layer inside it hidden and emptied, as [`Self::without_template_layers`] does, or `None`
    /// when there is none. When `n` is a template layer itself, it stays as it is.
    pub fn with_all_template_sublayers_emptied(n: &Arc<Node>) -> Option<Arc<Node>> {
        if n.is_template() { None } else { with_template_sublayers_emptied(n, false, true, None, &EmptiedMasks::default()) }
    }

    /// Put an empty group, which has no box, in place of each symbol instance, blend, envelope and
    /// repeat in `layers` that holds no art, going by this document's symbols. They draw nothing, but
    /// an instance of a symbol without art measures as a default square.
    pub fn empty_artless_objects(&self, layers: &mut [Arc<Node>]) {
        let changed: Vec<Option<Arc<Node>>> = {
            let symbols = self.symbol_boxes();
            // The callers measure with this document's symbols, which hold no copies.
            let (known, painted) = (std::collections::HashMap::new(), std::collections::HashMap::new());
            let mut artless = ArtlessObjects { symbols: &symbols, known, painted };
            layers.iter().map(|n| artless.emptied(n, false, None)).collect()
        };
        for (layer, new) in layers.iter_mut().zip(changed) {
            if let Some(new) = new {
                *layer = new;
            }
        }
    }

    /// The symbols whose art the appearance of an object reads through an instance ([`Reads`]), at
    /// any depth of symbols, and the symbols with 9-slice guides, with the symbols in their art. The
    /// guides cut the box of the whole art. Both are empty when no symbol's art holds a template layer.
    fn appearance_symbols(&self) -> (HashSet<&str>, HashSet<&str>) {
        let (mut template, mut seen) = (false, HashSet::new());
        for s in &self.symbols {
            crate::swatches::walk_with_masks_once(&s.art, &mut seen, &mut |n| template |= n.is_template());
        }
        if !template {
            return (HashSet::new(), HashSet::new());
        }
        let arts = self.arts_by_name();
        let mut found = vec![];
        for root in self.art_roots() {
            symbols_read_in(root, Reads::default(), &mut found);
        }
        let read_inside = |n, names: &mut _| symbols_read_in(n, Reads { effect: true, ..Reads::default() }, names);
        let read = with_symbols_inside(&arts, found, read_inside);
        let sliced = arts.keys().copied().filter(|name| self.symbol_nine_slice(name).is_some()).collect();
        (read, with_symbols_inside(&arts, sliced, symbols_shown_in))
    }

    /// The roots of every tree of the document's art: the layers, symbol definitions, graph designs,
    /// pattern swatches, the original of the pattern being edited and [`Self::mounted_art`].
    /// Opacity masks hang off nodes in these trees.
    pub fn art_roots(&self) -> impl Iterator<Item = &Arc<Node>> {
        self.layers
            .iter()
            .chain(self.symbols.iter().map(|s| &s.art))
            .chain(self.graph_designs.iter().map(|g| &g.art))
            .chain(self.patterns.iter().flat_map(|p| p.art.iter()))
            .chain(self.pattern_edit.iter().filter_map(|pe| pe.original.as_ref()).flat_map(|p| p.art.iter()))
            .chain(self.mounted_art.iter().map(|(n, _)| n))
    }

    /// [`Self::art_roots`], to change.
    pub fn art_roots_mut(&mut self) -> impl Iterator<Item = &mut Arc<Node>> {
        self.layers
            .iter_mut()
            .chain(self.symbols.iter_mut().map(|s| &mut s.art))
            .chain(self.graph_designs.iter_mut().map(|g| &mut g.art))
            .chain(self.patterns.iter_mut().flat_map(|p| p.art.iter_mut()))
            .chain(self.pattern_edit.iter_mut().filter_map(|pe| pe.original.as_mut()).flat_map(|p| p.art.iter_mut()))
            .chain(self.mounted_art.iter_mut().map(|(n, _)| n))
    }

    /// Does `wants` hold for a node anywhere in the document's art ([`Self::art_roots`]) or its
    /// opacity masks?
    pub fn any_node(&self, wants: impl Fn(&Node) -> bool) -> bool {
        let mut seen = HashSet::new();
        self.art_roots().any(|root| {
            let mut found = false;
            crate::swatches::walk_with_masks_once(root, &mut seen, &mut |n| found = found || wants(n));
            found
        })
    }

    /// Change with `f` every node for which `wants` holds, anywhere in the document's art (as
    /// [`Self::any_node`] looks). Only the trees that hold such a node are copied out of the art
    /// they share. The art of an opacity mask that objects share is changed once, and they share the
    /// changed art.
    pub fn edit_nodes_where(&mut self, wants: impl Fn(&Node) -> bool, mut f: impl FnMut(&mut Node)) {
        let mut masks = ChangedMasks::default();
        for root in self.art_roots_mut() {
            edit_branches_where(root, &wants, &mut f, &mut masks);
        }
    }

    /// Round every path's anchors and handles to `decimals` decimal places: path objects (with
    /// Live Corners' uncut outlines), blend spines, envelopes' top-object outlines and Intertwine
    /// areas, in the layers, symbol definitions, graph designs, pattern swatches (the one being
    /// edited included), opacity masks and the brushes kept as foreign data. Colors, transforms,
    /// opacity, live shapes' own sizes, meshes and type (its frames and paths included) are left
    /// as they are. The art of a symbol whose natural size ([`Self::symbol_natural_xf`]) is larger
    /// than the square its art is kept in gets the extra places that keep an instance of that size
    /// within `decimals` places.
    pub fn round_geometry(&mut self, decimals: u8) {
        let decimals = i32::from(decimals);
        let round = |v: f64, decimals: i32| {
            let scale = 10f64.powi(decimals);
            let r = (v * scale).round() / scale;
            if !r.is_finite() {
                v
            } else if r == 0.0 {
                // `-0.0` is written as `0.0`.
                0.0
            } else {
                r
            }
        };
        let fix = |n: &mut Node, decimals: i32| {
            let round_path = |path: &mut craft_geom::PathData| {
                for a in path.subpaths.iter_mut().flat_map(|s| s.anchors.iter_mut()) {
                    for p in [&mut a.p, &mut a.h_in, &mut a.h_out] {
                        *p = Point::new(round(p.x, decimals), round(p.y, decimals));
                    }
                }
            };
            match &mut n.kind {
                NodeKind::Path { path, live, .. } => {
                    round_path(path);
                    // Live Corners' uncut outline.
                    if let Some(LiveShape::Path { base, .. }) = live.as_deref_mut() {
                        round_path(base);
                    }
                }
                NodeKind::Blend { spec, .. } => {
                    if let Some(spine) = &mut spec.spine {
                        round_path(spine);
                    }
                }
                NodeKind::Envelope { kind, .. } => {
                    if let EnvelopeKind::TopObject { path, .. } = kind.as_mut() {
                        round_path(path);
                    }
                }
                _ => {}
            }
            if let Some(e) = n.extras_if_any() {
                for area in e.intertwine.as_deref_mut().into_iter().chain(e.intertwine_tiers.iter_mut()) {
                    round_path(area);
                }
            }
        };
        let symbol_decimals: Vec<i32> = self
            .symbols
            .iter()
            .map(|s| {
                let [w, _, _, h, ..] = self.symbol_natural_xf(&s.name).as_coeffs();
                decimals + w.max(h).max(1.0).log10().ceil() as i32
            })
            .collect();
        let roots = self
            .layers
            .iter_mut()
            .chain(self.graph_designs.iter_mut().map(|g| &mut g.art))
            .chain(self.patterns.iter_mut().flat_map(|p| p.art.iter_mut()))
            .chain(self.pattern_edit.iter_mut().filter_map(|pe| pe.original.as_mut()).flat_map(|p| p.art.iter_mut()))
            .map(|root| (root, decimals))
            .chain(self.symbols.iter_mut().map(|s| &mut s.art).zip(symbol_decimals));
        // A mask in the art of two symbols can be rounded to different places.
        let mut masks: HashMap<i32, ChangedMasks> = HashMap::new();
        for (root, decimals) in roots {
            placed_document::each_mut_with(Arc::make_mut(root), masks.entry(decimals).or_default(), &mut |n| fix(n, decimals));
        }
        if self.unknown.contains_key("brushes")
            && let Some(brushes) = self.unknown.get_mut("brushes")
        {
            round_json_paths(brushes, &|v| round(v, decimals));
        }
    }

    /// Make every live star a plain path of the outline it draws, for a save that versions before
    /// live stars read: in the art of the layers, symbols, graph designs, pattern swatches and the
    /// pattern definition that pattern editing's Cancel puts back (opacity-mask art included), and
    /// in the brush definitions.
    pub fn live_stars_to_paths(&mut self) {
        let is_star = |n: &Node| matches!(n.live_shape(), Some(LiveShape::Star { .. }));
        let mut plain = |n: &mut Node| {
            if let NodeKind::Path { live, .. } = &mut n.kind
                && matches!(live.as_deref(), Some(LiveShape::Star { .. }))
            {
                *live = None;
            }
        };
        let roots = self
            .layers
            .iter_mut()
            .chain(self.symbols.iter_mut().map(|s| &mut s.art))
            .chain(self.graph_designs.iter_mut().map(|g| &mut g.art))
            .chain(self.patterns.iter_mut().flat_map(|p| p.art.iter_mut()))
            .chain(self.pattern_edit.iter_mut().filter_map(|pe| pe.original.as_mut()).flat_map(|p| p.art.iter_mut()));
        let mut masks = ChangedMasks::default();
        for root in roots {
            edit_branches_where(root, &is_star, &mut plain, &mut masks);
        }
        if let Some(brushes) = self.unknown.get_mut("brushes") {
            json_stars_to_paths(brushes);
        }
    }
}

/// Take `live` off every serialized path object (`type: "path"`) in `v` whose live shape is a
/// star.
fn json_stars_to_paths(v: &mut serde_json::Value) {
    use serde_json::Value;
    match v {
        Value::Object(o) => {
            if o.get("type").and_then(Value::as_str) == Some("path")
                && o.get("live").and_then(|l| l.get("shape")).and_then(Value::as_str) == Some("star")
            {
                o.remove("live");
            }
            o.values_mut().for_each(json_stars_to_paths);
        }
        Value::Array(a) => a.iter_mut().for_each(json_stars_to_paths),
        _ => {}
    }
}

/// Has `n` a visible fill or stroke, and has it a visible effect?
fn visible_appearance(n: &Node) -> (bool, bool) {
    (n.appearance.items.iter().any(|i| i.visible()), n.appearance.effects.iter().any(|e| e.visible))
}

/// What the objects around a symbol instance have. An effect reads the art of every instance in the
/// object it is on; a fill or stroke of a layer or group reads the art of the instances in its
/// compound shapes.
#[derive(Clone, Copy, Default)]
struct Reads {
    paint: bool,
    effect: bool,
    compound_shape: bool,
    /// A blend, envelope or repeat, which places art by the boxes of its objects ([`places_by_boxes`]).
    placed: bool,
}

impl Reads {
    /// Does an appearance read the art of the symbol instance `n`, with `self` for the objects that hold
    /// it? An instance with a visible fill, stroke or effect of its own reads its art.
    fn instance(self, n: &Node) -> bool {
        let (paint, effect) = visible_appearance(n);
        paint || effect || self.effect || (self.paint && self.compound_shape)
    }

    /// For the objects in `n`, with `self` for the objects that hold `n`.
    fn inside(self, n: &Node) -> Self {
        let (paint, effect) = visible_appearance(n);
        Self {
            paint: self.paint || paint,
            effect: self.effect || effect,
            compound_shape: self.compound_shape || n.is_compound_shape(),
            placed: self.placed || places_by_boxes(n),
        }
    }
}

/// Call `f` with the symbol of every instance in `n`, whether an appearance reads its art and whether
/// its box places other art ([`Reads::placed`]), with `around` for the objects that hold `n`. An
/// object's appearance does not read its opacity mask, so the art of a mask that objects share gives the
/// same for each of them and is visited once. `seen` holds the masks visited in the tree.
fn each_instance<'a>(n: &'a Node, around: Reads, seen: &mut HashSet<*const Node>, f: &mut dyn FnMut(&'a str, bool, bool)) {
    if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
        f(symbol, around.instance(n), around.placed);
    }
    if let Some(mask) = n.extras().mask.as_deref()
        && seen.insert(Arc::as_ptr(&mask.art))
    {
        each_instance(&mask.art, Reads::default(), seen, f);
    }
    let around = around.inside(n);
    for c in n.children().into_iter().flatten() {
        each_instance(c, around, seen, f);
    }
}

/// Add to `found` the symbols of the instances in `n` whose art an appearance reads
/// ([`each_instance`]).
fn symbols_read_in<'a>(n: &'a Node, around: Reads, found: &mut Vec<&'a str>) {
    each_instance(n, around, &mut HashSet::new(), &mut |symbol, read, _| {
        if read {
            found.push(symbol);
        }
    });
}

/// Add to `found` the symbols of the instances in `n` whose art no appearance in `n` reads, each with
/// whether the box of the instance places other art: `n` is placed by boxes itself (`places`), or a
/// blend, envelope or repeat in it holds the instance.
fn symbols_unread_in<'a>(n: &'a Node, places: bool, found: &mut Vec<(&'a str, bool)>) {
    each_instance(n, Reads { placed: places, ..Reads::default() }, &mut HashSet::new(), &mut |symbol, read, placed| {
        if !read {
            found.push((symbol, placed));
        }
    });
}

/// `n` with the instances whose art an appearance reads ([`each_instance`]) showing the copies of their
/// symbols that `copies` gives by name, or `None` when nothing changes. `doc`: the document of `n`. `masks`
/// keeps the changed art of each mask for the other objects of `doc` that have it.
fn with_read_instances_apart(
    n: &Arc<Node>,
    around: Reads,
    copies: &HashMap<&str, String>,
    doc: &Document,
    masks: &mut ChangedMasks,
) -> Option<Arc<Node>> {
    let mut new: Option<Node> = None;
    if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
        && around.instance(n)
        && let Some(copy) = copies.get(symbol.as_str())
        && let NodeKind::SymbolInstance { symbol, .. } = &mut new.get_or_insert_with(|| Node::clone(n)).kind
    {
        symbol.clone_from(copy);
    }
    let mask = n.extras().mask.as_deref();
    if let Some(art) = mask.and_then(|m| masks.changed(&m.art, |art, masks| with_read_instances_apart(art, Reads::default(), copies, doc, masks)))
        && let Some(mask) = new.get_or_insert_with(|| Node::clone(n)).extras_if_any().and_then(|e| e.mask.as_mut())
    {
        mask.art = art;
    }
    let inside = around.inside(n);
    for (i, c) in n.children().into_iter().flatten().enumerate() {
        let Some(mut changed) = with_read_instances_apart(c, inside, copies, doc, masks) else { continue };
        if matches!(n.kind, NodeKind::Repeat(_)) {
            keep_template_name(&mut changed, template_name_in(c, Some(doc)), doc);
        }
        if let Some(slot) = new.get_or_insert_with(|| Node::clone(n)).children_mut().and_then(|children| children.get_mut(i)) {
            *slot = changed;
        }
    }
    new.map(Arc::new)
}

/// Name `n`, a source of a repeat of `doc` that may show another symbol now, `name`, by which a
/// Template Repeater finds the area it fills.
fn keep_template_name(n: &mut Arc<Node>, name: Option<&str>, doc: &Document) {
    if template_name_in(n, Some(doc)) != name {
        Arc::make_mut(n).name = name.map(Into::into);
    }
}

/// Whether [`Document::without_template_sublayers`] empties more of the symbol art `art` when an
/// appearance around an instance reads it.
fn emptied_when_read(art: &Arc<Node>) -> bool {
    let masks = EmptiedMasks::default();
    let unread = with_template_sublayers_emptied(art, false, false, None, &masks);
    with_template_sublayers_emptied(unread.as_ref().unwrap_or(art), true, false, None, &masks).is_some()
}

/// Add to `found` the symbol of every instance in `n`, the art of opacity masks included.
fn symbols_shown_in<'a>(n: &'a Node, found: &mut Vec<&'a str>) {
    crate::swatches::walk_with_masks_once(n, &mut HashSet::new(), &mut |n| {
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
            found.push(symbol);
        }
    });
}

/// The symbols `names` and those that `inside` finds in their art, in `arts` by name, at any depth.
fn with_symbols_inside<'a>(
    arts: &HashMap<&str, &'a Node>,
    mut names: Vec<&'a str>,
    inside: impl Fn(&'a Node, &mut Vec<&'a str>),
) -> HashSet<&'a str> {
    let mut all = HashSet::new();
    while let Some(name) = names.pop() {
        if all.insert(name)
            && let Some(art) = arts.get(name)
        {
            inside(art, &mut names);
        }
    }
    all
}

/// The boxes of the symbols, for art whose box 9-slice guides cut or, with `always`, whose box places
/// other art. `always`: an emptied template layer keeps its box when every template layer is emptied too.
#[derive(Clone, Copy)]
struct Sliced<'s, 'd> {
    boxes: &'s SymbolBoxes<'d>,
    always: bool,
}

/// The art of an opacity mask, and the art with its template layers emptied, which is `None` when nothing changes.
type EmptiedMask = (Arc<Node>, Option<Arc<Node>>);

/// What emptying the template layers made of the art of each opacity mask, by its address and by whether every
/// template layer is emptied. The objects that share a mask share the result. The art before the change is kept
/// here, so that no other art gets its address. One value serves one pass over some trees.
#[derive(Default)]
struct EmptiedMasks(RefCell<HashMap<(*const Node, bool), EmptiedMask>>);

impl EmptiedMasks {
    /// `art`, the art of an opacity mask, with its template layers emptied: every one for `all`. `None` when
    /// nothing changes.
    fn emptied(&self, art: &Arc<Node>, all: bool) -> Option<Arc<Node>> {
        let key = (Arc::as_ptr(art), all);
        if let Some((_, made)) = self.0.borrow().get(&key) {
            return made.clone();
        }
        let made = with_template_sublayers_emptied(art, false, all, None, self);
        self.0.borrow_mut().insert(key, (art.clone(), made.clone()));
        made
    }
}

/// `n` with the template layers in it emptied as [`Document::without_template_sublayers`] does, or
/// `None` when nothing changes. `read`: an object that holds `n` has a visible fill, stroke or
/// effect. `all`: every template layer is to be emptied, except in a blend, envelope or repeat that
/// holds other art, where the boxes of all its objects place what it draws. It looks in layers,
/// groups, blends, envelopes, repeats and Intertwine objects, and in the art of every object's opacity
/// mask, which the objects around the masked one don't read. The clipping path of a clipping layer or
/// group and the boundary of a Repeater stay as they are, but for the art of the opacity masks on them
/// and on the objects in them.
/// `sliced`, the boxes of the symbols: 9-slice guides cut the box of the art `n` is in, which counts
/// the hidden members of a group, so without `all`, or with [`Sliced::always`], a template layer keeps
/// its box, as a guide in place of its art.
fn with_template_sublayers_emptied(n: &Arc<Node>, read: bool, all: bool, sliced: Option<Sliced>, masks: &EmptiedMasks) -> Option<Arc<Node>> {
    // The guide paths left in emptied layers are not other art.
    let holds_other_art = |bare: &Node| {
        if sliced.is_some_and(|s| s.always) {
            with_template_members_emptied(n, read, true, None, masks).is_some_and(|bare| holds_objects(&bare))
        } else {
            holds_objects(bare)
        }
    };
    let new = match with_template_members_emptied(n, read, all, sliced, masks) {
        Some(bare) if all && places_by_boxes(n) && holds_other_art(&bare) => with_template_members_emptied(n, read, false, sliced, masks),
        new => new,
    };
    with_mask_templates_emptied(n, new, all, masks)
}

/// `new`, which is `n` changed or `None` for `n` as it is, with the template layers in the art of the
/// opacity mask of `n` emptied, or `None` when nothing changes.
fn with_mask_templates_emptied(n: &Arc<Node>, new: Option<Arc<Node>>, all: bool, masks: &EmptiedMasks) -> Option<Arc<Node>> {
    let Some(art) = n.extras().mask.as_deref().and_then(|m| masks.emptied(&m.art, all)) else {
        return new;
    };
    let mut masked = Arc::unwrap_or_clone(new.unwrap_or_else(|| n.clone()));
    // An emptied template layer has no mask any more.
    if let Some(mask) = masked.extras_if_any().and_then(|e| e.mask.as_mut()) {
        mask.art = art;
    }
    Some(Arc::new(masked))
}

/// Whether the boxes of all the objects in `n` place what it draws: those of a blend, envelope or
/// repeat do.
fn places_by_boxes(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_))
}

/// `n`, in the art of a symbol, with the objects in it hidden that a page without template layers does
/// not draw: template layers, and the symbol instances, blends, envelopes and repeats that hold no
/// other art. Each hidden object is in a group that is not hidden, because the box of a layer leaves
/// out its hidden members and that of a group does not. `None` when nothing changes. `bare` is `n` as
/// [`Document::without_template_layers`] has it, and `symbols` and `known` are those of that document,
/// for [`crate::SymbolBoxes::holds_art`]. A clipping path stays as it is. So does a blend, envelope or
/// repeat with a clipping path in it that a fill or stroke of a layer or group around it paints along.
/// `painted`: one of a layer or group that holds `n` paints. `clips`: the objects of `bare` that a
/// symbol instance paints.
fn with_undrawn_objects_hidden<'a>(
    symbols: &crate::SymbolBoxes<'a>,
    n: &Arc<Node>,
    bare: &'a Arc<Node>,
    painted: bool,
    clips: Option<&PaintedClips>,
    known: &mut HashMap<&'a str, bool>,
) -> Option<Arc<Node>> {
    let undrawn = match &n.kind {
        NodeKind::SymbolInstance { .. } | NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) => {
            !(painted && holds_clipping_path(bare) || symbols.holds_art(bare, known))
        }
        NodeKind::Layer { .. } | NodeKind::Group { .. } | NodeKind::Intertwine { .. } => n.is_template(),
        _ => return None,
    };
    if undrawn {
        return n.visible.then(|| {
            let hidden = Node { visible: false, ..Node::clone(n) };
            Arc::new(Node::group(n.id, vec![Arc::new(hidden)]))
        });
    }
    if places_by_boxes(n) {
        return None;
    }
    let painted = painted || n.appearance.paints_members() || clips.is_some_and(|clips| clips.0.contains(&Arc::as_ptr(bare)));
    let (children, bares) = (n.children()?, bare.children()?);
    let clip_at = n.clipping_path_index();
    let mut changed: Option<Vec<Arc<Node>>> = None;
    for (i, (c, bare)) in children.iter().zip(bares).enumerate().filter(|(i, _)| Some(*i) != clip_at) {
        if let Some(new) = with_undrawn_objects_hidden(symbols, c, bare, painted, clips, known)
            && let Some(slot) = changed.get_or_insert_with(|| children.clone()).get_mut(i)
        {
            *slot = new;
        }
    }
    let changed = changed?;
    let mut new = Node::clone(n);
    if let Some(held) = new.children_mut() {
        *held = changed;
    }
    Some(Arc::new(new))
}

/// Make the symbol instances in `n` whose boxes place other art show the copies of their symbols that
/// `copies` gives by name, for [`Document::with_placing_art_of`]. `places`: an object that holds `n`,
/// or the symbol it is the art of, is placed by boxes. Only the branches that hold such an instance
/// are copied out of the art they share. `drawn`: the document the symbols are of.
fn show_placing_copies(n: &mut Arc<Node>, places: bool, copies: &std::collections::HashMap<&str, String>, drawn: &Document) {
    fn holds(n: &Node, places: bool, copies: &std::collections::HashMap<&str, String>) -> bool {
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
            return places && copies.contains_key(symbol.as_str());
        }
        let places = places || places_by_boxes(n);
        n.children().into_iter().flatten().any(|c| holds(c, places, copies))
    }
    if copies.is_empty() || !holds(n, places, copies) {
        return;
    }
    let places = places || places_by_boxes(n);
    let node = Arc::make_mut(n);
    if let NodeKind::SymbolInstance { symbol, .. } = &mut node.kind
        && let Some(copy) = copies.get(symbol.as_str())
    {
        symbol.clone_from(copy);
    }
    let named = matches!(node.kind, NodeKind::Repeat(_));
    for c in node.children_mut().into_iter().flatten() {
        let name = if named { template_name_in(c, Some(drawn)).map(str::to_owned) } else { None };
        show_placing_copies(c, places, copies, drawn);
        if named {
            keep_template_name(c, name.as_deref(), drawn);
        }
    }
}

/// Whether `n` is or holds an object other than layers, groups and live objects.
fn holds_objects(n: &Node) -> bool {
    match &n.kind {
        NodeKind::Compound { .. } => true,
        NodeKind::Repeat(r) => r.repeated().iter().any(|c| holds_objects(c)),
        _ => n.children().is_none_or(|children| children.iter().any(|c| holds_objects(c))),
    }
}

/// [`with_template_sublayers_emptied`], with every template layer in a blend, envelope or repeat `n`
/// emptied for `all`.
fn with_template_members_emptied(n: &Arc<Node>, read: bool, all: bool, sliced: Option<Sliced>, masks: &EmptiedMasks) -> Option<Arc<Node>> {
    let children = match &n.kind {
        NodeKind::Compound { .. } => return None,
        _ => n.children()?,
    };
    let clip_at = n.clipping_path_index();
    let members = match &n.kind {
        NodeKind::Repeat(r) => r.repeated().len(),
        _ => children.len(),
    };
    // A template layer that nothing around it reads keeps its art, but a layer in it can read others.
    if n.is_template() && (read || all) {
        let bare = n.appearance.items.is_empty() && n.appearance.effects.is_empty() && n.extras().mask.is_none();
        if !n.visible && children.is_empty() && bare {
            return None;
        }
        let mut guide = None;
        if let Some(Sliced { boxes, always }) = sliced
            && (always || !all)
            && let Some(first) = children.first()
        {
            if children.len() == 1 && first.is_guide() {
                return None;
            }
            guide = n.geometric_bounds_with(boxes).map(|b| {
                let mut outline = Node::path(first.id, craft_geom::shapes::rectangle(b), Appearance::default());
                if let NodeKind::Path { guide, .. } = &mut outline.kind {
                    *guide = true;
                }
                // The art that the symbols in the layer hide draws nothing, but the 9-slice guides
                // cut the box of it too.
                if let Some(cut) = boxes.slicing_box(n).filter(|cut| *cut != b) {
                    outline.extras_mut().slicing_box = Some(cut);
                }
                // A repeat lays out its copies by the squares that stand for symbol instances, or by the
                // art of the symbols. It measures the layer itself for both.
                if n.geometric_bounds().is_some_and(|squares| squares != b) {
                    outline.extras_mut().laid_out_as = Some(n.clone());
                }
                Arc::new(outline)
            });
        }
        let mut empty = Node { visible: n.visible && guide.is_some(), ..Node::new(n.id, n.kind.clone()) };
        if let Some(held) = empty.children_mut() {
            held.clear();
            held.extend(guide);
        }
        // A guide as the clipping path has no box.
        if let NodeKind::Layer { clip, .. } = &mut empty.kind {
            *clip = false;
        }
        return Some(Arc::new(empty));
    }
    let (paint, effect) = visible_appearance(n);
    let read = read || paint || effect;
    with_changed_children(n, |i, c| {
        if i < members && Some(i) != clip_at {
            with_template_sublayers_emptied(c, read, all, sliced, masks)
        } else {
            with_templates_emptied_in_masks_alone(c, all, masks)
        }
    })
}

/// `n`, a clipping path or a boundary, with the template layers in the art of its opacity mask and
/// of those of the objects in it emptied, or `None` when nothing changes.
fn with_templates_emptied_in_masks_alone(n: &Arc<Node>, all: bool, masks: &EmptiedMasks) -> Option<Arc<Node>> {
    let new = with_changed_children(n, |_, c| with_templates_emptied_in_masks_alone(c, all, masks));
    with_mask_templates_emptied(n, new, all, masks)
}

/// `n` with each child that `change` gives a new node for, by its index, replaced by that node, or
/// `None` when nothing changes.
fn with_changed_children(n: &Arc<Node>, change: impl Fn(usize, &Arc<Node>) -> Option<Arc<Node>>) -> Option<Arc<Node>> {
    let children = n.children()?;
    let mut changed: Option<Vec<Arc<Node>>> = None;
    for (i, c) in children.iter().enumerate() {
        if let Some(new) = change(i, c)
            && let Some(slot) = changed.get_or_insert_with(|| children.clone()).get_mut(i)
        {
            *slot = new;
        }
    }
    let changed = changed?;
    let mut new = Node::clone(n);
    if let Some(held) = new.children_mut() {
        *held = changed;
    }
    Some(Arc::new(new))
}

/// Puts an empty group, which has no box, in place of each symbol instance, blend, envelope, repeat,
/// and clipping layer or group of a document that holds no art ([`crate::SymbolBoxes::holds_art`]).
/// [`Self::emptied`] gives the changed art, or `None` when nothing changes. It looks in layers, groups
/// and Intertwine objects, whose boxes are those of their members. A blend, envelope or repeat that
/// holds art stays as it is: the boxes of all its objects place what it draws. A clipping layer or
/// group that holds art stays too: its box is that of its clipping path. So does one that a fill or
/// stroke of a layer or group around it paints along.
///
/// A symbol instance that paints a clipping path of its symbol's art itself ([`painted_clips`]) shows
/// a copy of the symbol that keeps that clipping layer or group ([`Self::painted_symbols`]). The
/// symbol's other instances are measured without it.
struct ArtlessObjects<'s, 'a> {
    symbols: &'s crate::SymbolBoxes<'a>,
    /// What [`crate::SymbolBoxes::holds_art`] found for each symbol.
    known: std::collections::HashMap<&'a str, bool>,
    /// The copies of the symbols whose clipping paths instances paint, by the symbol's name.
    painted: std::collections::HashMap<&'a str, Vec<PaintedCopy>>,
}

/// The copy of a symbol that the instances which paint the same clipping paths of its art show.
#[derive(Default)]
struct PaintedCopy {
    name: String,
    /// The objects of the symbol's art that stay ([`PaintedClips::of`]).
    clips: PaintedClips,
}

impl PaintedCopy {
    /// The most copies of one symbol. The instances that paint yet other clipping paths share the
    /// last one, which keeps what any of them paints.
    const MAX: usize = 64;
}

/// The objects that [`painted_clips`] gives for the overrides of one symbol instance.
#[derive(Clone, Default, PartialEq, Eq)]
struct PaintedClips(std::collections::HashSet<*const Node>);

impl PaintedClips {
    /// Collects the clipping layers and groups on the way to each clipping path that `inst` paints
    /// in `art`. It also collects the layers and groups that `inst` paints and that clip or contain
    /// a clipping layer or group.
    fn of(art: &Node, inst: &Node) -> Self {
        let overrides = overrides_by_path(inst);
        Self(overrides.iter().flat_map(|(path, at)| painted_clips(art, path, at, &overrides)).map(std::ptr::from_ref).collect())
    }
}

impl<'s, 'a> ArtlessObjects<'s, 'a> {
    fn new(symbols: &'s crate::SymbolBoxes<'a>, drawn: &Document) -> Self {
        let mut artless = Self::looking_in(symbols, members_with_own_boxes, drawn);
        // The box of a symbol with 9-slice guides places its art, so it is measured with all of it.
        artless.painted.retain(|name, _| symbols.document().symbol_nine_slice(name).is_none());
        artless
    }

    /// Those with a copy for the instances that paint clipping paths in the objects that `members`
    /// gives, at any depth. The copies get names that `drawn` does not use: the document of `symbols`
    /// before template layers were emptied, whose art is shown again where it places other art.
    fn looking_in(symbols: &'s crate::SymbolBoxes<'a>, members: Members, drawn: &Document) -> Self {
        let doc = symbols.document();
        let mut painted = std::collections::HashMap::new();
        for root in doc.art_roots() {
            Self::find_painted_clips(symbols, root, members, &mut painted);
        }
        if !painted.is_empty() {
            let mut names = symbol_names(drawn);
            for (symbol, copies) in &mut painted {
                for copy in copies {
                    copy.name = free_name(format!("{symbol} painted"), &mut names);
                }
            }
        }
        Self { symbols, known: std::collections::HashMap::new(), painted }
    }

    /// Adds to `found`, by symbol, a copy for each set of clipping paths that the instances in `n`
    /// paint, looking for them in the objects that `members` gives.
    fn find_painted_clips(
        symbols: &crate::SymbolBoxes<'a>,
        n: &'a Node,
        members: Members,
        found: &mut std::collections::HashMap<&'a str, Vec<PaintedCopy>>,
    ) {
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
            && !n.extras().symbol_overrides.is_empty()
            && let Some(s) = symbols.symbol(symbol)
        {
            let clips = PaintedClips::of(&s.art, n);
            if !clips.0.is_empty() {
                let copies = found.entry(symbol).or_default();
                if !copies.iter().any(|c| c.clips == clips) {
                    if copies.len() < PaintedCopy::MAX {
                        copies.push(PaintedCopy { clips, ..Default::default() });
                    } else if let Some(last) = copies.last_mut() {
                        last.clips.0.extend(clips.0);
                    }
                }
            }
        }
        for c in members(n).into_iter().flatten() {
            Self::find_painted_clips(symbols, c, members, found);
        }
    }

    /// `n` with its artless objects emptied. `painted`: a fill or stroke of a layer or group that
    /// holds `n` paints. `clips`: the objects in `n` that stay because an instance paints them.
    fn emptied(&mut self, n: &'a Arc<Node>, painted: bool, clips: Option<&PaintedClips>) -> Option<Arc<Node>> {
        let paints_it = clips.is_some_and(|clips| clips.0.contains(&Arc::as_ptr(n)));
        let Some(children) = members_with_own_boxes(n) else {
            let may_be_artless = matches!(
                n.kind,
                NodeKind::Layer { .. }
                    | NodeKind::Group { .. }
                    | NodeKind::SymbolInstance { .. }
                    | NodeKind::Blend { .. }
                    | NodeKind::Envelope { .. }
                    | NodeKind::Repeat(_)
            );
            if !may_be_artless || paints_it || painted && holds_clipping_path(n) {
                return None;
            }
            if !self.symbols.holds_art(n, &mut self.known) {
                return Some(Arc::new(Node::group(n.id, vec![])));
            }
            return self.showing_painted_symbol(n);
        };
        let painted = painted || paints_it || n.appearance.paints_members();
        let mut changed: Option<Vec<Arc<Node>>> = None;
        for (i, c) in children.iter().enumerate() {
            if let Some(new) = self.emptied(c, painted, clips)
                && let Some(slot) = changed.get_or_insert_with(|| children.clone()).get_mut(i)
            {
                *slot = new;
            }
        }
        let changed = changed?;
        let mut new = Node::clone(n);
        if let Some(held) = new.children_mut() {
            *held = changed;
        }
        Some(Arc::new(new))
    }

    /// `n` showing the copy of its symbol, when it is an instance that paints a clipping path there.
    fn showing_painted_symbol(&self, n: &Node) -> Option<Arc<Node>> {
        let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { return None };
        let copies = self.painted.get(symbol.as_str())?;
        let clips = PaintedClips::of(&self.symbols.symbol(symbol)?.art, n);
        if clips.0.is_empty() {
            return None;
        }
        let copy = copies.iter().find(|c| c.clips == clips).or(copies.last())?;
        let mut new = n.clone();
        if let NodeKind::SymbolInstance { symbol, .. } = &mut new.kind {
            symbol.clone_from(&copy.name);
        }
        Some(Arc::new(new))
    }

    /// The copies of the symbols whose clipping paths instances paint: each with its artless objects
    /// emptied, but for the clipping layers and groups that the instances showing it paint.
    fn painted_symbols(mut self) -> Vec<Symbol> {
        let copies: Vec<(&'a Symbol, String, PaintedClips)> = self
            .painted
            .iter()
            .filter_map(|(name, copies)| Some((self.symbols.symbol(name)?, copies)))
            .flat_map(|(symbol, copies)| copies.iter().map(move |c| (symbol, c.name.clone(), c.clips.clone())))
            .collect();
        copies
            .into_iter()
            .map(|(symbol, name, clips)| {
                let art = self.emptied(&symbol.art, false, Some(&clips)).unwrap_or_else(|| symbol.art.clone());
                Symbol { name, art, dynamic: symbol.dynamic }
            })
            .collect()
    }

    /// Makes the instances in `d` that paint clipping paths of their symbols show copies of the
    /// symbols, which it adds: the art of `drawn` with its undrawn objects hidden
    /// ([`with_undrawn_objects_hidden`]), but for those that the instances showing the copy paint.
    /// The symbols of `d` are those of `drawn` and of the document of these boxes, with other art. An
    /// instance in a blend, envelope or repeat stays as it is.
    fn show_copies_with_hidden_objects(&mut self, d: &mut Document, drawn: &Document) {
        if self.painted.is_empty() {
            return;
        }
        for (whole, bare) in drawn.symbols.iter().zip(&self.symbols.document().symbols) {
            // An instance shows the first symbol of its name.
            if !self.symbols.symbol(&bare.name).is_some_and(|first| std::ptr::eq(first, bare)) {
                continue;
            }
            for copy in self.painted.get(bare.name.as_str()).into_iter().flatten() {
                let art = with_undrawn_objects_hidden(self.symbols, &whole.art, &bare.art, false, Some(&copy.clips), &mut self.known);
                d.copy_symbol_placement(drawn, &whole.name, &copy.name);
                d.symbols.push(Symbol { name: copy.name.clone(), art: art.unwrap_or_else(|| whole.art.clone()), dynamic: whole.dynamic });
            }
        }
        for root in d.art_roots_mut() {
            if let Some(new) = self.with_painted_symbols_shown(root) {
                *root = new;
            }
        }
    }

    /// `n` with each instance in it that paints a clipping path of its symbol showing the copy
    /// ([`Self::showing_painted_symbol`]), or `None` when nothing changes. Instances in a blend,
    /// envelope or repeat stay as they are.
    fn with_painted_symbols_shown(&self, n: &Arc<Node>) -> Option<Arc<Node>> {
        if matches!(n.kind, NodeKind::SymbolInstance { .. }) {
            return self.showing_painted_symbol(n);
        }
        let children = members_placed_alone(n)?;
        let mut changed: Option<Vec<Arc<Node>>> = None;
        for (i, c) in children.iter().enumerate() {
            if let Some(new) = self.with_painted_symbols_shown(c)
                && let Some(slot) = changed.get_or_insert_with(|| children.clone()).get_mut(i)
            {
                *slot = new;
            }
        }
        let changed = changed?;
        let mut new = Node::clone(n);
        if let Some(held) = new.children_mut() {
            *held = changed;
        }
        Some(Arc::new(new))
    }
}

/// Gives the members of an object to look in, or `None` for an object whose members are left out.
type Members = fn(&Node) -> Option<&Vec<Arc<Node>>>;

/// The members of any object whose members are not placed by the boxes of one another
/// ([`places_by_boxes`]).
fn members_placed_alone(n: &Node) -> Option<&Vec<Arc<Node>>> {
    if places_by_boxes(n) { None } else { n.children() }
}

/// The members of a layer or group without a clipping path, or of an Intertwine object, whose boxes
/// make up its box; `None` for any other object.
fn members_with_own_boxes(n: &Node) -> Option<&Vec<Arc<Node>>> {
    match &n.kind {
        NodeKind::Layer { children, clip: false, .. } | NodeKind::Group { children, clip: false } | NodeKind::Intertwine { children } => {
            Some(children)
        }
        _ => None,
    }
}

/// The names of the symbols of `d` and of those that its instances show, which may be missing.
pub(crate) fn symbol_names(d: &Document) -> std::collections::HashSet<String> {
    let mut names: std::collections::HashSet<String> = d.symbols.iter().map(|s| s.name.clone()).collect();
    for root in d.art_roots() {
        add_shown_symbol_names(root, &mut names);
    }
    names
}

/// Adds to `names` the names of the symbols that the instances in `root` (its opacity masks
/// included) show, which may be missing.
pub(crate) fn add_shown_symbol_names(root: &Node, names: &mut std::collections::HashSet<String>) {
    crate::swatches::walk_with_masks_once(root, &mut HashSet::new(), &mut |n| {
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
            && !names.contains(symbol)
        {
            names.insert(symbol.clone());
        }
    });
}

/// `name`, with as many `+` after it as make it new in `names`, which takes it.
fn free_name(mut name: String, names: &mut std::collections::HashSet<String>) -> String {
    while !names.insert(name.clone()) {
        name.push('+');
    }
    name
}

/// Whether `n` is or holds a clipping layer or group. A fill or stroke of a layer or group around it
/// paints along its clipping path, whatever it clips.
fn holds_clipping_path(n: &Node) -> bool {
    has_clipping_path(n) || n.children().into_iter().flatten().any(|c| holds_clipping_path(c))
}

fn has_clipping_path(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Layer { clip: true, .. } | NodeKind::Group { clip: true, .. })
}

type OverridesByPath<'a> = HashMap<&'a [u32], Vec<&'a SymbolOverride>>;

/// Groups an instance's overrides by target path, preserving their order at each target.
fn overrides_by_path(inst: &Node) -> OverridesByPath<'_> {
    let mut paths = OverridesByPath::new();
    for o in inst.extras().symbol_overrides.iter().filter(|o| o.path.len() <= crate::symbol_overrides::MAX_PATH_DEPTH) {
        paths.entry(&o.path).or_default().push(o);
    }
    paths
}

/// Returns the clipping layers and groups along a painted clipping path, or the painted container
/// that holds clipping paths. A container at zero opacity hides paint on its descendants, using
/// its overridden opacity when present and its stored opacity otherwise.
fn painted_clips<'n>(art: &'n Node, path: &[u32], at: &[&SymbolOverride], overrides: &OverridesByPath<'_>) -> Vec<&'n Node> {
    let mut clips = vec![];
    let (mut n, mut paints) = (art, false);
    for (depth, &i) in path.iter().enumerate() {
        let Some(c) = crate::symbol_overrides::part(n, &[i]) else { return vec![] };
        if overrides.get(&path[..depth]).and_then(|at| SymbolOverride::overridden_opacity(at)).unwrap_or(n.opacity) <= 0.0 {
            return vec![];
        }
        if has_clipping_path(n) {
            clips.push(n);
            paints |= n.clipping_path_index() == Some(i as usize);
        }
        n = c;
    }
    if !SymbolOverride::draws_with_overrides(n, at) {
        return vec![];
    }
    if matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. }) && holds_clipping_path(n) {
        clips.push(n);
        paints = true;
    }
    if paints { clips } else { vec![] }
}

/// Returns whether the symbol instance `inst` paints along a clipping path in `art`.
fn paints_clips(art: &Node, inst: &Node) -> bool {
    let overrides = overrides_by_path(inst);
    overrides.iter().any(|(path, at)| !painted_clips(art, path, at, &overrides).is_empty())
}

impl<'a> crate::SymbolBoxes<'a> {
    /// Whether `n` holds art, hidden or not: whether it has bounds ([`Node::visual_bounds`]), with the
    /// art of a symbol instance, which has bounds without any, looked for in its symbol, and that of a
    /// blend, envelope, repeat or Intertwine object in the objects it draws. A clipping path is art
    /// only when it paints ([`Node::clip_paint`]), a fill or stroke of a layer or group in `n` paints
    /// along it, or a symbol instance paints along it in its symbol's art itself
    /// ([`crate::SymbolOverride`]). `known`: what the walk found for each symbol it came to; an
    /// instance of a symbol in that symbol's own art holds none.
    pub fn holds_art(&self, n: &'a Node, known: &mut std::collections::HashMap<&'a str, bool>) -> bool {
        if matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. }) && n.appearance.paints_members() && holds_clipping_path(n) {
            return true;
        }
        match &n.kind {
            NodeKind::Layer { children, clip: true, .. } | NodeKind::Group { children, clip: true } => {
                let Some((clip, mut clipped)) = crate::split_clipping_path(children) else { return false };
                let paint = clip.clip_paint();
                paint.background.is_some() || paint.fill.is_some() || paint.stroke.is_some() || clipped.any(|c| self.holds_art(c, known))
            }
            NodeKind::Layer { clip: false, .. }
            | NodeKind::Group { clip: false, .. }
            | NodeKind::Blend { .. }
            | NodeKind::Envelope { .. }
            | NodeKind::Intertwine { .. } => n.editing_children().iter().any(|c| self.holds_art(c, known)),
            NodeKind::Repeat(r) => r.repeated().iter().any(|c| self.holds_art(c, known)),
            NodeKind::SymbolInstance { symbol, .. } => {
                if self.symbol(symbol).is_some_and(|s| paints_clips(&s.art, n)) {
                    return true;
                }
                if let Some(held) = known.get(symbol.as_str()) {
                    return *held;
                }
                known.insert(symbol, false);
                let held = self.symbol(symbol).is_some_and(|s| self.holds_art(&s.art, known));
                known.insert(symbol, held);
                held
            }
            _ => n.visual_bounds().is_some(),
        }
    }
}

/// Change with `f` the nodes of `n`'s tree (opacity-mask art included) for which `wants` holds,
/// copying out of the shared art only the branches that hold one. `masks` keeps, for the other objects that
/// have a mask, whether its art holds one and its changed art, so all calls with one `masks` have the same
/// `wants` and `f`. [`Document::edit_nodes_where`] does it in every tree of a document.
pub fn edit_branches_where(n: &mut Arc<Node>, wants: &impl Fn(&Node) -> bool, f: &mut impl FnMut(&mut Node), masks: &mut ChangedMasks) {
    if holds_node(n, wants, masks) {
        edit_node_where(Arc::make_mut(n), wants, f, masks);
    }
}

/// Does `wants` hold for a node of `n`'s tree, opacity-mask art included? `masks` keeps the answer for the art
/// of each mask, which is searched once.
fn holds_node(n: &Node, wants: &impl Fn(&Node) -> bool, masks: &mut ChangedMasks) -> bool {
    wants(n)
        || n.extras().mask.as_deref().is_some_and(|m| masks.holds(&m.art, |art, masks| holds_node(art, wants, masks)))
        || n.children().into_iter().flatten().any(|c| holds_node(c, wants, masks))
}

/// [`edit_branches_where`] for a `node` that is copied already.
fn edit_node_where(node: &mut Node, wants: &impl Fn(&Node) -> bool, f: &mut impl FnMut(&mut Node), masks: &mut ChangedMasks) {
    if wants(node) {
        f(node);
    }
    if let Some(m) = node.extras_if_any().and_then(|e| e.mask.as_mut()) {
        let changed = masks.changed(&m.art, |art, masks| {
            let mut edited = art.clone();
            edit_branches_where(&mut edited, wants, f, masks);
            (!Arc::ptr_eq(&edited, art)).then_some(edited)
        });
        if let Some(art) = changed {
            m.art = art;
        }
    }
    for c in node.children_mut().into_iter().flatten() {
        edit_branches_where(c, wants, f, masks);
    }
}

/// Round with `round` the anchors of the paths in `v`, nodes in their file form kept as JSON: every
/// `{"subpaths": [{"anchors": [{"p", "in", "out"}]}]}` outside type (`{"type": "text"}`), as
/// [`Document::round_geometry`] rounds the nodes it holds.
fn round_json_paths(v: &mut serde_json::Value, round: &impl Fn(f64) -> f64) {
    use serde_json::Value;
    match v {
        Value::Object(o) => {
            if o.get("type").and_then(Value::as_str) == Some("text") {
                return;
            }
            if let Some(subpaths) = o.get_mut("subpaths").and_then(Value::as_array_mut) {
                let anchors = subpaths.iter_mut().filter_map(|s| s.get_mut("anchors").and_then(Value::as_array_mut)).flatten();
                for a in anchors.filter_map(Value::as_object_mut) {
                    let points = a.iter_mut().filter(|(k, _)| matches!(k.as_str(), "p" | "in" | "out")).filter_map(|(_, v)| v.as_array_mut());
                    for xy in points {
                        for n in xy.iter_mut().filter(|n| n.is_f64()) {
                            if let Some(r) = n.as_f64().and_then(|x| serde_json::Number::from_f64(round(x))) {
                                *n = Value::Number(r);
                            }
                        }
                    }
                }
            }
            for c in o.values_mut() {
                round_json_paths(c, round);
            }
        }
        Value::Array(a) => {
            for c in a {
                round_json_paths(c, round);
            }
        }
        _ => {}
    }
}

/// Graphic styles.
impl Document {
    /// Index of the graphic style named `name`.
    pub fn graphic_style_index(&self, name: &str) -> Option<usize> {
        self.graphic_styles.iter().position(|g| g.name == name)
    }

    /// The graphic style named `name`.
    pub fn graphic_style(&self, name: &str) -> Option<&GraphicStyle> {
        self.graphic_styles.iter().find(|g| g.name == name)
    }

    /// The graphic style with id `id` (0 never matches).
    pub fn graphic_style_by_id(&self, id: u32) -> Option<&GraphicStyle> {
        self.graphic_styles.iter().find(|g| g.id != 0 && g.id == id)
    }

    /// An id no graphic style has.
    pub fn next_graphic_style_id(&self) -> u32 {
        free_id(self.graphic_styles.iter().map(|g| g.id))
    }

    /// The id of graphic style `index`, assigning one if it has none yet.
    pub fn graphic_style_id(&mut self, index: usize) -> u32 {
        if self.graphic_styles[index].id == 0 {
            self.graphic_styles[index].id = self.next_graphic_style_id();
        }
        self.graphic_styles[index].id
    }

    /// The default name of a new graphic style: the first free "Graphic Style N", N counting on
    /// from the number of styles.
    pub fn new_graphic_style_name(&self) -> String {
        (self.graphic_styles.len() + 1..).map(|i| format!("Graphic Style {i}")).find(|n| self.graphic_style(n).is_none()).unwrap_or_default()
    }

    /// `base`, or the first free "`base` N" (N from 2) when a symbol already has that name.
    pub fn unique_symbol_name(&self, base: &str) -> String {
        let taken = |n: &str| self.symbols.iter().any(|s| s.name == n);
        if !taken(base) {
            return base.to_string();
        }
        (2..).map(|i| format!("{base} {i}")).find(|n| !taken(n)).unwrap_or_else(|| base.to_string())
    }

    /// Symbol Options › Registration for `name` (default: centre).
    pub fn symbol_registration(&self, name: &str) -> SymbolRegistration {
        self.unknown
            .get(SYMBOL_REGISTRATION)
            .and_then(|m| m.get(name))
            .and_then(|v| v.as_u64())
            .and_then(SymbolRegistration::from_u64)
            .unwrap_or_default()
    }

    /// Set or clear (when centre) the registration point stored for `name`.
    pub fn set_symbol_registration(&mut self, name: &str, reg: SymbolRegistration) {
        let m = self.unknown.entry(SYMBOL_REGISTRATION.to_string()).or_insert_with(|| serde_json::json!({}));
        let Some(o) = m.as_object_mut() else { return };
        if reg.is_center() {
            o.remove(name);
            if o.is_empty() {
                self.unknown.remove(SYMBOL_REGISTRATION);
            }
        } else {
            o.insert(name.into(), serde_json::json!(reg.0));
        }
    }

    /// Move the size, Symbol Options, and variant record for symbol `from` to `to`, its new name. They
    /// stay as they are stored, those that can't be read included. What is stored under `to` goes.
    pub fn rename_symbol_settings(&mut self, from: &str, to: &str) {
        if from == to {
            return;
        }
        for key in
            [crate::SYMBOL_SIZES, SYMBOL_REGISTRATION, SYMBOL_EXPORT_TYPE, SYMBOL_NINE_SLICE, crate::SYMBOL_PIXEL_ALIGNED, crate::SYMBOL_VARIANTS]
        {
            let Some(settings) = self.unknown.get_mut(key).and_then(|m| m.as_object_mut()) else { continue };
            match settings.remove(from) {
                Some(setting) => settings.insert(to.into(), setting),
                None => settings.remove(to),
            };
            if settings.is_empty() {
                self.unknown.remove(key);
            }
        }
    }

    /// Where the registration point of symbol instance `n` is on the page: the point of its
    /// symbol's art box (measured with `symbols`) on the 9-point grid of Symbol Options ›
    /// Registration, placed by the instance's transform and its perspective projection, if any.
    /// Other object kinds have no registration point.
    /// The art box uses the same sizing fallback as an unplaced symbol instance.
    pub fn instance_registration_point(&self, n: &Node, symbols: &crate::SymbolBoxes) -> Option<Point> {
        let (flat, projected) = self.instance_registration_points(n, symbols)?;
        Some(projected.unwrap_or(flat))
    }

    /// The same registration point before projection, and its projected position when it has one.
    /// A size transform that collapses projected art keeps the existing projection, so its pivot
    /// must be the flat point in that case.
    pub fn instance_registration_points(&self, n: &Node, symbols: &crate::SymbolBoxes) -> Option<(Point, Option<Point>)> {
        let NodeKind::SymbolInstance { symbol, xf } = &n.kind else { return None };
        let own = Node::new(n.id, NodeKind::SymbolInstance { symbol: symbol.clone(), xf: craft_geom::Affine::IDENTITY });
        let art = own.geometric_bounds_with(symbols)?;
        let flat = *xf * craft_geom::reference_point(art, usize::from(self.symbol_registration(symbol).0));
        Some((flat, n.projection().and_then(|projection| projection.apply(flat))))
    }

    /// Symbol Options › Export Type for `name` (default: Movie Clip).
    pub fn symbol_export_type(&self, name: &str) -> SymbolExportType {
        self.unknown.get(SYMBOL_EXPORT_TYPE).and_then(|m| m.get(name)).and_then(SymbolExportType::from_value).unwrap_or_default()
    }

    /// Set or clear (when Movie Clip, the default) the export type stored for `name`.
    pub fn set_symbol_export_type(&mut self, name: &str, kind: SymbolExportType) {
        if kind.is_default() {
            self.clear_symbol_export_type(name);
            return;
        }
        let m = self.unknown.entry(SYMBOL_EXPORT_TYPE.to_string()).or_insert_with(|| serde_json::json!({}));
        let Some(o) = m.as_object_mut() else { return };
        o.insert(name.into(), serde_json::json!(kind.id()));
    }

    /// Drop any stored export type for `name` (Movie Clip default).
    pub fn clear_symbol_export_type(&mut self, name: &str) {
        let Some(m) = self.unknown.get_mut(SYMBOL_EXPORT_TYPE) else { return };
        let Some(o) = m.as_object_mut() else { return };
        o.remove(name);
        if o.is_empty() {
            self.unknown.remove(SYMBOL_EXPORT_TYPE);
        }
    }

    /// Symbol Options › 9-slice guides for `name`: `None` when 9-slice scaling is off (default). A
    /// symbol of a placed document has the guides its file gives it.
    pub fn symbol_nine_slice(&self, name: &str) -> Option<SymbolNineSlice> {
        if let Some(guides) = self.placed_reads.symbol_guides.get(name) {
            return Some(*guides);
        }
        self.unknown.get(SYMBOL_NINE_SLICE).and_then(|m| m.get(name)).and_then(SymbolNineSlice::from_value)
    }

    /// Turn 9-slice scaling on with `guides`, or off with `None`, for `name`.
    pub fn set_symbol_nine_slice(&mut self, name: &str, guides: Option<SymbolNineSlice>) {
        let Some(g) = guides else {
            let Some(o) = self.unknown.get_mut(SYMBOL_NINE_SLICE).and_then(|m| m.as_object_mut()) else { return };
            o.remove(name);
            if o.is_empty() {
                self.unknown.remove(SYMBOL_NINE_SLICE);
            }
            return;
        };
        let m = self.unknown.entry(SYMBOL_NINE_SLICE.to_string()).or_insert_with(|| serde_json::json!({}));
        if let Some(o) = m.as_object_mut() {
            o.insert(name.into(), g.to_value());
        }
    }
}

/// An id (never 0) none of `used` has: one past the largest, or, when that is the largest there
/// is (a damaged file), the smallest one free.
pub(crate) fn free_id(used: impl Iterator<Item = u32>) -> u32 {
    let mut used: Vec<u32> = used.collect();
    if let Some(next) = used.iter().max().copied().unwrap_or(0).checked_add(1) {
        return next;
    }
    used.sort_unstable();
    used.dedup();
    // Ids 1, 2, 3… as far as they are all taken: the first that isn't follows them.
    let taken = used.iter().filter(|&&id| id != 0).zip(1u32..).take_while(|&(&id, n)| id == n).count();
    u32::try_from(taken).map_or(u32::MAX, |n| n.saturating_add(1))
}

impl Document {
    /// Make the next id allocated at least `next`: ids handed out outside the layer tree (such
    /// as an importer's opacity mask and pattern art), which [`Document::fix_next_id`] doesn't see.
    pub fn reserve_ids(&mut self, next: u64) {
        self.next_id = self.next_id.max(next.min(MAX_NEXT_ID));
    }
}
