//! The spot inks that brush art and pattern tiles print, for the gradients that cover this art.
//!
//! In an overprinting form a color leaves the plates alone that its color space does not name (ISO
//! 32000-1, 8.6.7). A gradient or gradient mesh that covers earlier art there names the spot inks of
//! that art at 0%, beside its own inks ([`Exporter::covered_spots`]).

use std::collections::BTreeSet;
use std::sync::Arc;

use vectorcraft_brush::serde_json::Value;
use vectorcraft_brush::{Brush, BrushKind, Colorization, colorize};
use vectorcraft_doc::ImageBlob;
use vectorcraft_doc::live::shows_hidden_members;
use vectorcraft_doc::pattern::{MAX_SEARCHED_TILE_LEVELS as MAX_LEVELS, MAX_SEARCHED_TILE_OBJECTS as MAX_VISITED};
use vectorcraft_doc::symbol_overrides::{instance_art, stain};

use super::exporter::q;
use super::images::image_colorize;
use super::paint::{process_ink, shown_points};
use super::tile_inks::paints;
use super::{AppearanceItem, Document, Exporter, GradientKind, HashMap, Node, NodeKind, Paint, Standard, TextObject};

/// The names of the spot swatches whose inks a gradient covers.
pub(super) type CoveredSpots = Arc<[String]>;

/// Each ink has its own bit for the first 127 inks. Further inks share the last bit.
pub(super) type InkSet = u128;

const LAST_BIT: usize = (InkSet::BITS - 1) as usize;

/// The spot inks found in art so far. A set of them is a bit for each, in the order they are found.
#[derive(Default)]
pub(super) struct SpotInks {
    names: Vec<String>,
    indices: HashMap<String, usize>,
    /// The spot inks of the document that have a plate of their own, once looked for.
    document: Option<BTreeSet<String>>,
    /// The mask for all document spot inks, once needed.
    all: Option<InkSet>,
    /// The inks of the patterns and symbols searched so far, by address.
    known: HashMap<usize, InkSet>,
    /// For each brush that recolors its art, by address, the last stroke paint searched and the inks of the
    /// art in it. The brush is held, so that its address stays in use.
    recolored: HashMap<usize, (Arc<Brush>, Paint, InkSet)>,
    visited: usize,
}

/// Whether `n` is drawn: it is not hidden, fully transparent, a template or a guide.
fn shows(n: &Node) -> bool {
    n.visible && n.opacity > 0.0 && !n.is_template() && !n.is_guide()
}

/// Whether the clipping path `n` draws anything besides clipping: fills, strokes, type or Crop Marks. Another
/// group that is a clipping path only clips, whatever its members paint.
pub(super) fn draws_as_clip(n: &Node) -> bool {
    n.paints_as_clip() || n.clips_as_type() || n.appearance.has_crop_marks()
}

impl SpotInks {
    /// The names of the set `inks`.
    pub(super) fn named(&self, inks: InkSet) -> CoveredSpots {
        let found = |i: usize| (inks >> i.min(LAST_BIT)) & 1 == 1;
        self.names.iter().enumerate().filter(|(i, _)| found(*i)).map(|(_, name)| name.clone()).collect()
    }

    /// The inks that `art` prints.
    pub(super) fn art<'n>(&mut self, ex: &Exporter, art: impl IntoIterator<Item = &'n Node>) -> InkSet {
        self.nodes(ex, art.into_iter().filter(|n| shows(n)), 0)
    }

    /// The inks that fill or stroke `i` prints, those of its brush included.
    pub(super) fn item(&mut self, ex: &Exporter, i: &AppearanceItem) -> InkSet {
        self.item_at(ex, i, false, 0)
    }

    /// The spot inks of `doc` that have a plate of their own.
    fn document(&mut self, doc: &Document) -> &BTreeSet<String> {
        self.document.get_or_insert_with(|| doc.spot_ink_names().into_iter().filter(|name| process_ink(name).is_none()).collect())
    }

    /// The ink of swatch `name`, when it has a plate of its own.
    fn ink(&mut self, doc: &Document, name: &str) -> InkSet {
        if !self.document(doc).contains(name) {
            return 0;
        }
        let at = if let Some(&at) = self.indices.get(name) {
            at
        } else {
            let at = self.names.len();
            self.names.push(name.to_owned());
            self.indices.insert(name.to_owned(), at);
            at
        };
        1 << at.min(LAST_BIT)
    }

    /// Every spot ink of `doc`: Registration prints them all, and art past the limits can.
    fn every(&mut self, doc: &Document) -> InkSet {
        if let Some(inks) = self.all {
            return inks;
        }
        let names = self.document(doc).clone();
        let inks = names.iter().fold(0, |inks, name| inks | self.ink(doc, name));
        self.all = Some(inks);
        inks
    }

    /// The inks of a color at `tint` linked to swatch `link`.
    fn link(&mut self, doc: &Document, link: Option<&str>, tint: f32) -> InkSet {
        match link {
            Some(vectorcraft_color::swatch::REGISTRATION) if tint > 0.0 => self.every(doc),
            Some(name) if tint > 0.0 => self.ink(doc, name),
            _ => 0,
        }
    }

    fn paint(&mut self, ex: &Exporter, p: &Paint, level: usize) -> InkSet {
        match p {
            Paint::None => 0,
            Paint::Solid { swatch, tint, .. } => self.link(ex.doc, swatch.as_deref(), *tint),
            // These are written as images in process colors.
            Paint::Gradient(g) if matches!(g.gradient.kind, GradientKind::Freeform | GradientKind::Contour) => 0,
            Paint::Gradient(g) => {
                let drawn = g.gradient.stops.iter().zip(g.gradient.drawn_stops()).filter_map(|(s, draws)| draws.then_some(s));
                drawn.fold(0, |inks, s| inks | self.link(ex.doc, s.swatch.as_deref(), s.tint))
            }
            Paint::Pattern { pattern, .. } => {
                let doc = ex.doc;
                let Some(def) = doc.pattern(pattern) else { return 0 };
                let key = std::ptr::from_ref(def).addr();
                if let Some(inks) = self.known.get(&key) {
                    return *inks;
                }
                let tiles = self.nodes(ex, def.art.iter().map(|n| &**n).filter(|n| shows(n)), level + 1);
                let inks = if self.document(doc).is_empty() || self.all == Some(tiles) {
                    tiles
                } else if self.visited >= MAX_VISITED {
                    self.every(doc)
                } else {
                    // The pattern is written in this paint where the page can't hold its tiles.
                    self.visited = self.visited.saturating_add(def.stand_in_work());
                    if self.visited > MAX_VISITED {
                        self.every(doc)
                    } else {
                        let stand_in = def.stand_in_paint(ex.brush_plate.is_some(), &|st| ex.brushes.stroke(doc, st).is_some());
                        tiles | stand_in.map_or(0, |found| self.paint(ex, &found.paint, level))
                    }
                };
                self.known.insert(key, inks);
                inks
            }
        }
    }

    /// The inks of `art`, that of the pattern or symbol at address `key`, searched once.
    fn shared<'n>(&mut self, ex: &Exporter, key: usize, art: impl IntoIterator<Item = &'n Node>, level: usize) -> InkSet {
        if let Some(inks) = self.known.get(&key) {
            return *inks;
        }
        let inks = self.nodes(ex, art, level + 1);
        self.known.insert(key, inks);
        inks
    }

    fn symbol(&mut self, ex: &Exporter, name: &str, level: usize) -> InkSet {
        let Some(symbol) = ex.symbols.symbol(name) else { return 0 };
        // An instance shows its symbol's art whether or not the art itself is hidden.
        self.shared(ex, std::ptr::from_ref(symbol).addr(), [&*symbol.art], level)
    }

    /// The inks of the art that instance `n` of symbol `name` shows, in the paints that the instance gives it.
    fn instance(&mut self, ex: &Exporter, n: &Node, name: &str, level: usize) -> InkSet {
        let extras = n.extras();
        if extras.symbol_overrides.is_empty() && extras.repeater_color.is_none() && stain(n).is_none() {
            return self.symbol(ex, name, level);
        }
        let Some(symbol) = ex.symbols.symbol(name).filter(|_| !self.document(ex.doc).is_empty()) else { return InkSet::default() };
        // Past the limit the art is neither counted nor copied.
        if self.visited <= MAX_VISITED {
            self.visited = self.visited.saturating_add(symbol.art.count());
        }
        if self.visited > MAX_VISITED {
            return self.every(ex.doc);
        }
        self.nodes(ex, [&instance_art(&symbol.art, n)], level + 1)
    }

    /// The inks of fill or stroke `i`. A step of a blend can take the paint of a row from one key, and its
    /// visibility, opacity and width from the other, so in a key (`in_blend`) a row that is not drawn counts.
    fn item_at(&mut self, ex: &Exporter, i: &AppearanceItem, in_blend: bool, level: usize) -> InkSet {
        let drawn = if in_blend { !i.paint().is_none() } else { paints(i) && i.opacity() > 0.0 };
        if !drawn || self.document(ex.doc).is_empty() {
            return 0;
        }
        let brush = match i {
            AppearanceItem::Stroke(st) => ex.brushes.stroke(ex.doc, st),
            _ => None,
        };
        let uses_paint = brush.as_ref().is_none_or(|b| matches!(b.kind, BrushKind::Calligraphic(_) | BrushKind::Bristle(_)));
        let mut inks = if uses_paint { self.paint(ex, i.paint(), level) } else { 0 };
        for e in i.effects().iter().filter(|e| e.visible) {
            inks |= self.settings(ex.doc, &e.params);
        }
        if let Some(brush) = brush {
            inks |= self.brush_art(ex, &brush, i.paint(), level);
        }
        inks
    }

    /// The inks of the art of `brush` on a stroke of `paint`.
    fn brush_art(&mut self, ex: &Exporter, brush: &Arc<Brush>, paint: &Paint, level: usize) -> InkSet {
        let mode = brush.kind.colorization();
        let art = brush.art().into_iter().filter(|n| shows(n));
        if mode == Colorization::None {
            return self.nodes(ex, art, level + 1);
        }
        let key = Arc::as_ptr(brush).addr();
        if let Some((_, known, inks)) = self.recolored.get(&key)
            && known == paint
        {
            return *inks;
        }
        let inks = art.fold(0, |inks, n| {
            // Past the limit the art is not copied.
            if self.visited > MAX_VISITED {
                return inks | self.every(ex.doc);
            }
            let mut recolored = n.clone();
            colorize(&mut recolored, mode, paint);
            inks | self.nodes(ex, [&recolored], level + 1)
        });
        self.recolored.insert(key, (Arc::clone(brush), paint.clone(), inks));
        inks
    }

    /// The inks of the swatches that the settings `params` of an effect name.
    fn settings(&mut self, doc: &Document, params: &Value) -> InkSet {
        let (mut inks, mut rest) = (0, vec![params]);
        while let Some(v) = rest.pop() {
            match v {
                Value::Array(items) => rest.extend(items),
                Value::Object(fields) => {
                    if let Some(name) = fields.get("swatch").and_then(Value::as_str) {
                        inks |= self.link(doc, Some(name), 1.0);
                    }
                    rest.extend(fields.values());
                }
                _ => {}
            }
        }
        inks
    }

    /// The inks of the objects `art` and those in them. Past the limits, every ink of the document.
    fn nodes<'n>(&mut self, ex: &Exporter, art: impl IntoIterator<Item = &'n Node>, level: usize) -> InkSet {
        if self.document(ex.doc).is_empty() {
            return 0;
        }
        let mut objects = vec![];
        if level > MAX_LEVELS || !art.into_iter().all(|n| self.add_shown(n, &mut objects, false)) {
            return self.every(ex.doc);
        }
        objects.into_iter().fold(0, |inks, (m, in_blend)| inks | self.object(ex, m, in_blend, level))
    }

    /// Adds `n` and the objects in it that are drawn to `objects`, each with whether it is in a key of a
    /// blend. Returns `false` once past the limit. A compound path paints its members with its own fills and
    /// strokes, and only some objects paint as a clipping path ([`Node::clip_paint`]), whose Crop Marks draw
    /// too. The steps of a blend can show its hidden keys, also when `n` is a member of one (`in_blend`).
    fn add_shown<'n>(&mut self, n: &'n Node, objects: &mut Vec<(&'n Node, bool)>, in_blend: bool) -> bool {
        self.visited = self.visited.saturating_add(1);
        if self.visited > MAX_VISITED {
            return false;
        }
        objects.push((n, in_blend));
        if matches!(n.kind, NodeKind::Compound { .. }) {
            return true;
        }
        let (clip, blended) = (n.clipping_path_index(), shows_hidden_members(n, in_blend));
        let members = n.children().into_iter().flatten().enumerate();
        let paints = |at: usize, c: &Node| Some(at) != clip || draws_as_clip(c);
        let mut drawn = members.filter(|(at, c)| (blended || shows(c)) && paints(*at, c));
        drawn.all(|(_, c)| self.add_shown(c, objects, blended))
    }

    /// The inks of object `n`, which can be in a key of a blend (`in_blend`), without those of the objects in
    /// it. Crop Marks are drawn in Registration.
    fn object(&mut self, ex: &Exporter, n: &Node, in_blend: bool, level: usize) -> InkSet {
        let mut inks = self.content(ex, n, level);
        let type_path = if let NodeKind::Text(t) = &n.kind {
            inks |= self.characters(ex, t, in_blend, level);
            t.type_path_appearance()
        } else {
            None
        };
        // A symbol instance draws no rows of its own: its fill stains the art ([`Self::instance`]).
        let instance = matches!(n.kind, NodeKind::SymbolInstance { .. });
        for look in std::iter::once(&*n.appearance).chain(type_path) {
            for i in look.items.iter().filter(|_| !instance) {
                inks |= self.item_at(ex, i, in_blend, level);
            }
            if look.has_crop_marks() {
                inks |= self.every(ex.doc);
            }
            for e in look.effects.iter().filter(|e| e.visible) {
                inks |= self.settings(ex.doc, &e.params);
            }
        }
        // The paints of an image's colorization and of an instance's changes are counted by `content`.
        let colorize = n.extras().colorize.as_deref().filter(|_| !matches!(n.kind, NodeKind::Image(_)));
        let repeater = n.extras().repeater_color.as_deref().filter(|_| !instance);
        for p in colorize.into_iter().chain(repeater) {
            inks |= self.paint(ex, p, level);
        }
        inks
    }

    /// The inks of the characters of `t`. In a key of a blend (`in_blend`), a clear fill or stroke counts too
    /// ([`Self::item_at`]).
    fn characters(&mut self, ex: &Exporter, t: &TextObject, in_blend: bool, level: usize) -> InkSet {
        let mut inks = InkSet::default();
        for style in t.runs.iter().map(|r| &r.style) {
            if in_blend || style.fill_opacity > 0.0 {
                inks |= self.paint(ex, &style.fill, level);
            }
            if in_blend || (style.has_stroke() && style.stroke_opacity > 0.0) {
                inks |= self.paint(ex, &style.stroke, level);
            }
        }
        inks
    }

    /// The inks of what object `n` holds beside its paints.
    fn content(&mut self, ex: &Exporter, n: &Node, level: usize) -> InkSet {
        match &n.kind {
            NodeKind::Mesh(m) if m.is_valid() => shown_points(m).iter().fold(0, |inks, p| inks | self.paint(ex, &p.paint(), level)),
            NodeKind::Mesh(m) => m.points.iter().fold(0, |inks, p| inks | self.paint(ex, &p.paint(), level)),
            NodeKind::Image(im) => {
                let im = ex.doc.shown_image(n, im);
                let Some(blob) = ex.doc.image_blob(&im) else { return 0 };
                if ex.left_out.contains(&im.key) {
                    return 0;
                }
                if let Some(p) = image_colorize(n, Some(blob)) {
                    return self.colorized(ex, p);
                }
                self.image_plates(ex, blob)
            }
            NodeKind::SymbolInstance { symbol, .. } => self.instance(ex, n, symbol, level),
            NodeKind::Text(t) => {
                let inline = t.runs.iter().filter_map(|r| r.inline.as_ref());
                inline.fold(0, |inks, art| inks | self.symbol(ex, &art.symbol, level))
            }
            // The file of a placed document names its own swatches.
            NodeKind::PlacedDocument(_) => self.every(ex.doc),
            _ => 0,
        }
    }

    /// The spot inks in a separated image, including the spot channels over a PSD's process base.
    fn image_plates(&mut self, ex: &Exporter, blob: &ImageBlob) -> InkSet {
        let eligible = if blob.is_psd_separated() {
            !ex.plain_rgb && ex.image_left_out.is_none()
        } else {
            matches!(ex.separated_plate_eligibility(blob), Ok(true))
        };
        if !eligible {
            return 0;
        }
        let Some(image) = blob.separated() else {
            return blob.spot_plates().iter().fold(0, |inks, (name, _)| inks | self.ink(ex.doc, name));
        };
        let inked = image.spots().filter(|p| p.data.iter().any(|v| *v > 0));
        inked.fold(0, |inks, p| inks | self.ink(ex.doc, &p.name))
    }

    /// The spot inks available to a solid colorized image's DeviceN space.
    fn colorized(&mut self, ex: &Exporter, p: &Paint) -> InkSet {
        let Paint::Solid { swatch: Some(name), tint, .. } = p else { return 0 };
        if q(*tint) == 0 || ex.plain_rgb || ex.out.standard == Standard::PdfA2b {
            return 0;
        }
        if name == vectorcraft_color::swatch::REGISTRATION {
            let doc = ex.doc;
            let names = self.document(doc);
            let spots = doc.swatches_iter().filter(|s| s.spot && names.contains(&s.name)).count();
            if super::krilla::color::device_n::Process::ALL.len() + spots > ex.most_colorants {
                return 0;
            }
        }
        self.link(ex.doc, Some(name), *tint)
    }
}

impl Exporter<'_> {
    /// The spot inks of earlier art that gradients and meshes drawn now cover ([`Self::covers_art`]). None in
    /// the art of an opacity mask, which prints no ink.
    pub(super) fn covered_spots(&self) -> CoveredSpots {
        self.gradients_cover.clone().filter(|_| self.covers_art() && self.image_left_out.is_none()).unwrap_or_default()
    }

    /// Notes that a gradient drawn next covers earlier art that prints the spot inks `covered`, besides
    /// what gradients there cover already. `None` when it covers none.
    pub(super) fn cover_spots(&mut self, covered: Option<CoveredSpots>) {
        let Some(covered) = covered else { return };
        self.gradients_cover = Some(match self.gradients_cover.take() {
            Some(outer) if !outer.is_empty() => {
                let new = covered.iter().filter(|name| !outer.contains(*name));
                outer.iter().chain(new).cloned().collect()
            }
            _ => covered,
        });
    }

    /// The covered spot inks ([`Self::covered_spots`]) that are not among `own` and have room in a color
    /// space beside `taken` colorants, and whether some have none.
    pub(super) fn covered_spots_beside(&self, own: &[&str], taken: usize) -> (Vec<String>, bool) {
        let mut names: Vec<String> = self.covered_spots().iter().filter(|name| !own.contains(&name.as_str())).cloned().collect();
        let room = self.most_colorants.saturating_sub(taken);
        let left_out = names.len() > room;
        names.truncate(room);
        (names, left_out)
    }
}

#[cfg(test)]
mod tests {
    use craft_geom::{Rect, shapes};
    use vectorcraft_brush::{ArtBrush, append};
    use vectorcraft_color::{Color, Swatch};
    use vectorcraft_doc::{Appearance, NodeId, PatternDef};

    use super::*;

    /// A brush that keeps its own colors prints the inks of its art, and one that recolors its art prints the
    /// ink of the stroke. Both are found through a pattern whose tile holds the stroke.
    #[test]
    fn a_brushed_stroke_in_a_pattern_prints_the_inks_its_brush_draws() {
        let square = |look: Appearance| Node::path(NodeId(0), shapes::rectangle(Rect::new(1.0, 1.0, 3.0, 3.0)), look);
        let ink = |name: &str| Paint::Solid { color: Color::cmyk(0.0, 1.0, 0.0, 0.0), swatch: Some(name.into()), tint: 1.0 };
        for (case, colorization, inks) in
            [("the art's own colors", Colorization::None, ["Art"]), ("tints of the stroke", Colorization::Tints, ["Stroke"])]
        {
            let mut d = Document::new(100.0, 100.0);
            for name in ["Art", "Stroke"] {
                d.swatches.push(Swatch { name: name.into(), paint: Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)), global: true, spot: true });
            }
            let art = square(Appearance::basic(ink("Art"), Paint::None, 0.0));
            let kind = BrushKind::Art(ArtBrush { art, colorization, ..Default::default() });
            append(&mut d, &[Brush { name: "Ribbon".into(), kind }]);
            let mut dot = square(Appearance::basic(Paint::None, ink("Stroke"), 1.0));
            dot.appearance.stroke_mut().unwrap().brush = Some("Ribbon".into());
            d.patterns.push(PatternDef { tile: Rect::new(0.0, 0.0, 5.0, 5.0), ..PatternDef::new("Dots", vec![Arc::new(dot)]) });

            let covered = square(Appearance::basic(vectorcraft_doc::pattern::pattern_paint("Dots"), Paint::None, 0.0));
            let settings = crate::PdfSettings::default();
            let ex = Exporter::new(&d, &settings);
            let mut spots = SpotInks::default();
            let found = spots.art(&ex, [&covered]);
            assert_eq!(*spots.named(found), inks, "{case}");
        }
    }

    /// A pattern can be written in the first color of its art, also when that art has become an image, and
    /// when it is a gradient that is an image in process colors itself. It prints the ink of that color too,
    /// and not those of the other stops of a gradient.
    #[test]
    fn a_pattern_prints_the_ink_of_the_paint_that_stands_in_for_it() {
        use vectorcraft_color::{Gradient, GradientPaint, GradientStop};

        let gold = Color::cmyk(0.0, 0.2, 1.0, 0.0);
        let square = |paint: Paint| {
            let look = Appearance::basic(paint, Paint::None, 0.0);
            Node::path(NodeId(0), shapes::rectangle(Rect::new(1.0, 1.0, 3.0, 3.0)), look)
        };
        let gradient = |kind: GradientKind| {
            let stops = [("Gold", 0.0), ("Silver", 1.0)].map(|(ink, at)| GradientStop { swatch: Some(ink.into()), ..GradientStop::new(at, gold) });
            Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(kind, stops.to_vec()))))
        };
        let ink = Paint::Solid { color: gold, swatch: Some("Gold".into()), tint: 1.0 };
        for (case, paint, becomes_image) in [
            ("a solid paint", ink, true),
            ("a gradient", gradient(GradientKind::Linear), true),
            ("a gradient written as an image", gradient(GradientKind::Contour), false),
        ] {
            let mut d = Document::new(100.0, 100.0);
            for name in ["Gold", "Silver"] {
                d.swatches.push(Swatch { name: name.into(), paint: Paint::solid(gold), global: true, spot: true });
            }
            let mut dots = PatternDef::new("Dots", vec![Arc::new(square(paint))]);
            if becomes_image {
                dots.stand_in_art = dots.art_to_stand_in(&|_| false);
                dots.art = vec![Arc::new(square(Paint::solid(Color::WHITE)))];
            }
            d.patterns.push(dots);

            let covered = square(vectorcraft_doc::pattern::pattern_paint("Dots"));
            let settings = crate::PdfSettings::default();
            let ex = Exporter::new(&d, &settings);
            let mut spots = SpotInks::default();
            let found = spots.art(&ex, [&covered]);
            assert_eq!(*spots.named(found), ["Gold"], "{case}");
        }
    }

    /// The stand-in search shares the object budget of the tile search. When it cannot fit,
    /// the pattern can cover every spot ink.
    #[test]
    fn a_pattern_past_the_spot_search_limit_covers_every_ink() {
        let gold = Color::cmyk(0.0, 0.2, 1.0, 0.0);
        let ink = Paint::Solid { color: gold, swatch: Some("Gold".into()), tint: 1.0 };
        let dot = Node::path(NodeId(0), shapes::rectangle(Rect::new(1.0, 1.0, 3.0, 3.0)), Appearance::basic(ink, Paint::None, 0.0));
        let mut d = Document::new(100.0, 100.0);
        for name in ["Gold", "Silver"] {
            d.swatches.push(Swatch { name: name.into(), paint: Paint::solid(gold), global: true, spot: true });
        }
        d.patterns.push(PatternDef::new("Dots", vec![Arc::new(dot)]));
        let paint = vectorcraft_doc::pattern::pattern_paint("Dots");
        let settings = crate::PdfSettings::default();
        let ex = Exporter::new(&d, &settings);
        let cases: [(usize, &[_]); _] = [(3, &["Gold"]), (2, &["Gold", "Silver"]), (1, &["Gold", "Silver"])];
        for (left, expected) in cases {
            let mut spots = SpotInks { visited: MAX_VISITED - left, ..Default::default() };
            let inks = spots.paint(&ex, &paint, 0);
            assert_eq!(&*spots.named(inks), expected, "{left} objects left");
            spots.visited = 0;
            assert_eq!(spots.paint(&ex, &paint, 0), inks, "the result is cached");
            assert_eq!(spots.visited, 0);
        }
    }
}
