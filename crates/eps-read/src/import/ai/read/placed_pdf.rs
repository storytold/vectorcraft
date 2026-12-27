//! The patterns and spot inks that the art of placed PDFs (`/ForeignObject`) paints with.
//!
//! The PDF importer names them within one PDF, so they are kept here apart from the file's own, for
//! all the readers of one import. A pattern gets a name no other pattern or swatch of the file has,
//! and the same tile from several PDFs is kept once. A spot ink is linked by a name of its own until
//! the file's colors are known ([`super::Reader::finish`]), which decide the swatch it gets.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{DefaultHasher, Hasher};

use vectorcraft_color::Color;
use vectorcraft_color::recolor::ColorKey;
use vectorcraft_doc::ImageBlob;
use vectorcraft_doc::swatches::{map_node_paints, visit_node_paints, walk_with_masks};

use super::super::plates;
use super::profile::ForeignColors;
use super::types::MAX_PATTERNS;
use super::{Arc, Document, Global, Node, NodeId, NodeKind, Paint, PatternDef, ShownNames, Swatch, obj};

/// The name of a placed PDF's pattern, numbered when the file has it. The page's own patterns are
/// `Pattern 1`, `Pattern 2` and so on.
const PATTERN_NAME: &str = "Placed Pattern";

/// Most spot inks kept in one import. The colors of the others are read unlinked.
const MAX_INKS: usize = 1024;

/// A spot ink of a placed PDF.
#[derive(Clone, Debug)]
pub(super) struct PlacedInk {
    /// What the art read links to until the ink has a swatch.
    pub(super) link: String,
    /// The ink's name in the PDF.
    pub(super) name: String,
    /// Its color at 100 %.
    pub(super) color: Color,
}

impl PlacedInk {
    /// Its swatch, named `name`.
    pub(super) fn swatch(&self, name: String) -> Swatch {
        Swatch { name, paint: Paint::solid(self.color), global: true, spot: true }
    }

    /// Is `color` this ink's color, but for rounding?
    pub(super) fn is(&self, color: &Color) -> bool {
        same_color(color, &self.color)
    }
}

/// Are `a` and `b` one color, but for rounding?
fn same_color(a: &Color, b: &Color) -> bool {
    ColorKey::of(a).near(&ColorKey::of(b))
}

/// The patterns and spot inks kept from the placed PDFs of one import.
#[derive(Debug, Default)]
pub(super) struct PlacedParts {
    /// The patterns, each after those its tile paints with. Their objects have no ids yet.
    patterns: Vec<PatternDef>,
    /// The places in `patterns` of the patterns with one [`tile_hash`].
    by_hash: HashMap<u64, Vec<usize>>,
    /// The names of `patterns`.
    names: HashSet<String>,
    /// How the PDFs of `patterns` have their colors, by the patterns' names.
    colors: HashMap<String, ForeignColors>,
    inks: Vec<PlacedInk>,
    /// The links of `inks`.
    links: HashSet<String>,
    /// The inks that separated images have plates for, by the images' keys.
    image_links: HashMap<String, Vec<PlateInk>>,
    /// A PDF whose art was read has a spot ink past [`MAX_INKS`].
    inks_left_out: bool,
}

/// The name of a separated image's plate, and its ink.
type PlateInk = (String, InkOf);

/// The ink of a plate.
#[derive(Clone, Debug)]
enum InkOf {
    /// One kept, by its link.
    Kept(String),
    /// One past [`MAX_INKS`], by its color.
    LeftOut(Color),
}

/// How one placed PDF's art takes the patterns and inks kept: the names they have here by those in
/// the PDF, and the patterns, inks and image plates it adds ([`PlacedParts::keep`]).
#[derive(Debug, Default)]
pub(super) struct Brought {
    patterns: HashMap<String, String>,
    links: HashMap<String, String>,
    added: Vec<(u64, PatternDef)>,
    /// How the PDF has its colors.
    colors: ForeignColors,
    inks: Vec<PlacedInk>,
    image_links: HashMap<String, Vec<PlateInk>>,
    /// Every spot ink of the PDF is kept.
    pub(super) all_inks: bool,
    /// A pattern of the PDF isn't kept: the import has [`MAX_PATTERNS`].
    pub(super) patterns_left_out: bool,
}

impl Brought {
    /// The objects of the patterns the PDF adds.
    pub(super) fn objects(&self) -> usize {
        self.added.iter().flat_map(|(_, p)| &p.art).fold(0, |sum, n| sum.saturating_add(n.count_with_masks()))
    }

    /// `n`, an object of the PDF, and what it holds painting with the patterns and inks as they are
    /// named here. A pattern that isn't kept paints nothing: its name in the PDF can be another
    /// pattern's in the document. The other colors keep their values, unlinked.
    pub(super) fn rename(&self, n: &mut Node) {
        map_node_paints(n, &mut |paint| {
            if let Paint::Pattern { pattern, xf } = paint {
                let kept = self.patterns.get(pattern);
                return Some(kept.map_or(Paint::None, |name| Paint::Pattern { pattern: name.clone(), xf: *xf }));
            }
            let mut paint = paint.clone();
            let mut changed = false;
            if let Paint::Gradient(g) = &mut paint {
                changed = g.swatch.take().is_some();
            }
            changed |= paint.map_links(&mut |_, link, _| {
                let Some(read) = link.take() else { return false };
                *link = self.links.get(&read).cloned();
                true
            });
            changed.then_some(paint)
        });
    }
}

impl PlacedParts {
    pub(super) fn is_empty(&self) -> bool {
        self.patterns.is_empty() && self.inks.is_empty()
    }

    /// Is `name` one of the patterns kept?
    pub(super) fn has_pattern(&self, name: &str) -> bool {
        self.names.contains(name)
    }

    /// The tile of the pattern `name`, when it is one of those kept.
    pub(super) fn tile(&self, name: &str) -> Option<craft_geom::Rect> {
        self.patterns.iter().find(|p| self.names.contains(name) && p.name == name).map(|p| p.tile)
    }

    /// Does `link` name an ink kept?
    pub(super) fn has_link(&self, link: &str) -> bool {
        self.links.contains(link)
    }

    /// The patterns and spot inks of `pdf`, the document a placed PDF was read as, whose colors are as
    /// `colors` says. A pattern with the tile and art of one kept takes its name when the colors of
    /// both PDFs are alike, since equal colors can be other ones in a color profile, and the others get
    /// names of `names`, up to [`MAX_PATTERNS`] in one import. Nothing is kept until [`Self::keep`], so
    /// a PDF that is left out takes none of the room for the patterns and inks of the others.
    pub(super) fn read(&self, pdf: &Document, colors: &ForeignColors, names: &mut ShownNames) -> Brought {
        let mut brought = Brought { all_inks: true, colors: colors.clone(), ..Brought::default() };
        let mut inks_left_out: HashMap<String, Color> = HashMap::new();
        for swatch in pdf.swatches.iter().filter(|s| s.spot) {
            let Paint::Solid { color, .. } = &swatch.paint else { continue };
            let link = format!("{}\n{}", swatch.name, ColorKey::of(color));
            if !self.links.contains(&link) && brought.links.get(&swatch.name) != Some(&link) {
                if self.inks.len() + brought.inks.len() >= MAX_INKS {
                    brought.all_inks = false;
                    inks_left_out.insert(swatch.name.clone(), *color);
                    continue;
                }
                // Shortened as the names of the file's own colors are.
                let name = obj::short_swatch_name(&swatch.name).unwrap_or_else(|| swatch.name.clone());
                brought.inks.push(PlacedInk { link: link.clone(), name, color: *color });
            }
            brought.links.insert(swatch.name.clone(), link);
        }
        if !(brought.links.is_empty() && inks_left_out.is_empty()) {
            for (key, image) in &pdf.images {
                let plates = image.spot_plates().into_iter().filter_map(|(name, _)| {
                    let kept = brought.links.get(&name).cloned().map(InkOf::Kept);
                    let ink = kept.or_else(|| inks_left_out.get(&name).copied().map(InkOf::LeftOut))?;
                    Some((name, ink))
                });
                let links: Vec<PlateInk> = plates.collect();
                if !links.is_empty() {
                    brought.image_links.insert(key.clone(), links);
                }
            }
        }
        // The importer puts the patterns a tile paints with before it.
        for read in &pdf.patterns {
            let mut def = read.clone();
            for n in &mut def.art {
                let n = Arc::make_mut(n);
                each_object(n, &mut |n| n.id = NodeId(0));
                n.keep_strokes_in_range();
                brought.rename(n);
            }
            let hash = tile_hash(&def);
            let same = self.by_hash.get(&hash).into_iter().flatten().filter_map(|i| self.patterns.get(*i));
            let kept = same.filter(|p| self.colors_of(&p.name) == *colors);
            let added = brought.added.iter().filter(|(h, _)| *h == hash).map(|(_, p)| p);
            let known = kept.chain(added).find(|p| p.tile == def.tile && p.art == def.art).map(|p| p.name.clone());
            let name = match known {
                Some(name) => name,
                None => {
                    let place = self.patterns.len() + brought.added.len();
                    if place >= MAX_PATTERNS {
                        brought.patterns_left_out = true;
                        continue;
                    }
                    // Defined as a name that patterns of the file don't have.
                    let name = names.define(Global::Pattern, &format!("{PATTERN_NAME}\n\0{place}"));
                    def.name.clone_from(&name);
                    brought.added.push((hash, def));
                    name
                }
            };
            brought.patterns.insert(read.name.clone(), name);
        }
        brought
    }

    /// Keep the patterns, inks and image plates that `brought` adds.
    pub(super) fn keep(&mut self, brought: Brought) {
        self.inks_left_out |= !brought.all_inks;
        self.links.extend(brought.inks.iter().map(|ink| ink.link.clone()));
        self.inks.extend(brought.inks);
        self.image_links.extend(brought.image_links);
        for (hash, def) in brought.added {
            self.by_hash.entry(hash).or_default().push(self.patterns.len());
            self.names.insert(def.name.clone());
            self.colors.insert(def.name.clone(), brought.colors.clone());
            self.patterns.push(def);
        }
    }

    /// How the PDF of the pattern `name`, one of those kept, has its colors.
    pub(super) fn colors_of(&self, name: &str) -> ForeignColors {
        self.colors.get(name).cloned().flatten()
    }

    /// The warning when a placed PDF read has a spot ink past [`MAX_INKS`]. The PDF can be in a symbol
    /// that is left out later, so the warning says how the inks are read and not that art has them.
    pub(super) fn inks_warning(&self) -> Option<String> {
        self.inks_left_out.then(|| format!("spot inks of placed PDFs past the first {MAX_INKS} are read as plain colors"))
    }

    /// The patterns kept that `used` or the tile of another of them paints with, taken out, with ids
    /// of `doc` for their objects. `used` takes what their tiles paint with.
    pub(super) fn take_patterns(&mut self, used: &mut PaintsUsed, doc: &mut Document) -> Vec<PatternDef> {
        let mut patterns = vec![];
        for mut def in std::mem::take(&mut self.patterns).into_iter().rev() {
            if !used.patterns.contains(&def.name) {
                continue;
            }
            for n in &mut def.art {
                used.art(n);
                each_object(Arc::make_mut(n), &mut |n| n.id = doc.alloc_id());
            }
            patterns.push(def);
        }
        patterns.reverse();
        patterns
    }

    /// The inks kept that `used` paints with or has separated images of, in the order they were read.
    pub(super) fn inks_in(&self, used: &PaintsUsed) -> Vec<&PlacedInk> {
        let plates = used.images.iter().filter_map(|key| self.image_links.get(key)).flatten();
        let plates: HashSet<&String> = plates.filter_map(|(_, ink)| if let InkOf::Kept(link) = ink { Some(link) } else { None }).collect();
        self.inks.iter().filter(|ink| used.links.contains(&ink.link) || plates.contains(&ink.link)).collect()
    }

    /// Names the plates of the separated images in `images` after the swatches of their inks, which
    /// `swatches` has by the inks' links. The plate of an ink past [`MAX_INKS`] keeps its name when the
    /// spot swatch of that name has the ink's color. It gets a number when the name is another color's
    /// or a color group's, since the image would show it in that color. `taken` has the names in use,
    /// each with its color when it is a spot swatch's. The result is the new keys of the images
    /// renamed, by their old ones ([`plates::rename`]).
    pub(super) fn name_plates(
        &self,
        swatches: &HashMap<String, String>,
        taken: &HashMap<String, Option<Color>>,
        images: &mut BTreeMap<String, ImageBlob>,
    ) -> HashMap<String, String> {
        let names = self.image_links.iter().map(|(key, inks)| {
            let mut new: HashMap<String, String> = HashMap::new();
            for (plate, ink) in inks {
                let name = match ink {
                    InkOf::Kept(link) => swatches.get(link).cloned(),
                    InkOf::LeftOut(color) if taken.get(plate).copied().flatten().is_some_and(|have| same_color(&have, color)) => None,
                    // Not the name of another plate of the image either, which needs one for each.
                    InkOf::LeftOut(_) => Some(plates::free_name(plate, |name| {
                        taken.contains_key(name) || new.values().any(|n| n == name) || inks.iter().any(|(n, _)| n == name && n != plate)
                    })),
                };
                if let Some(name) = name.filter(|name| name != plate) {
                    new.insert(plate.clone(), name);
                }
            }
            (key.clone(), new)
        });
        plates::rename(images, names)
    }
}

/// The names of the patterns and swatches that some art paints with, and the keys of its images.
#[derive(Debug, Default)]
pub(super) struct PaintsUsed {
    patterns: HashSet<String>,
    links: HashSet<String>,
    images: HashSet<String>,
}

impl PaintsUsed {
    pub(super) fn paint(&mut self, paint: &Paint) {
        match paint {
            Paint::Pattern { pattern, .. } => {
                self.patterns.insert(pattern.clone());
            }
            Paint::Solid { swatch, .. } => self.links.extend(swatch.clone()),
            Paint::Gradient(g) => self.links.extend(g.gradient.stops.iter().filter_map(|s| s.swatch.clone())),
            Paint::None => {}
        }
    }

    /// An image of the art, by its key.
    pub(super) fn image(&mut self, key: &str) {
        self.images.insert(key.to_string());
    }

    /// The paints and images of `n` and what it holds.
    pub(super) fn art(&mut self, n: &Node) {
        visit_node_paints(n, &mut |paint| self.paint(paint));
        walk_with_masks(n, &mut |n| {
            if let NodeKind::Image(image) = &n.kind {
                self.image(&image.key);
            }
        });
    }
}

/// A hash of the tile and the art of `def`, whose name isn't part of it. Patterns with one hash can
/// still differ.
fn tile_hash(def: &PatternDef) -> u64 {
    struct Feed(DefaultHasher);
    impl std::io::Write for Feed {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            Hasher::write(&mut self.0, bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut feed = Feed(DefaultHasher::new());
    // Art that can't be written hashes as the part before it.
    let _ = serde_json::to_writer(&mut feed, &(def.tile, &def.art));
    feed.0.finish()
}

/// Calls `f` on `n`, the art of its opacity mask and its children, and on theirs.
fn each_object(n: &mut Node, f: &mut dyn FnMut(&mut Node)) {
    f(n);
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
        each_object(Arc::make_mut(&mut mask.art), f);
    }
    for c in n.children_mut().into_iter().flatten() {
        each_object(Arc::make_mut(c), f);
    }
}

#[cfg(test)]
mod tests {
    use craft_geom::PathData;
    use kurbo::{Affine, Rect};
    use vectorcraft_doc::Appearance;

    use super::*;

    /// A path filled with `fill`.
    fn filled(id: u64, fill: Paint) -> Node {
        Node::path(NodeId(id), PathData::default(), Appearance::basic(fill, Paint::None, 1.0))
    }

    /// A pattern named `name` with one object, filled with `fill`, in a tile of `side`.
    fn pattern(name: &str, side: f64, fill: Paint) -> PatternDef {
        let mut def = PatternDef::new(name, vec![Arc::new(filled(7, fill))]);
        def.tile = Rect::new(0.0, 0.0, side, side);
        def
    }

    fn paint_of(name: &str) -> Paint {
        Paint::Pattern { pattern: name.into(), xf: Affine::IDENTITY }
    }

    fn pdf(patterns: Vec<PatternDef>) -> Document {
        let mut doc = Document::new(10.0, 10.0);
        doc.patterns = patterns;
        doc
    }

    /// The patterns that `n` paints with once it is taken from the PDF of `brought`.
    fn renamed(brought: &Brought, name: &str) -> HashSet<String> {
        let mut n = filled(1, paint_of(name));
        brought.rename(&mut n);
        let mut used = PaintsUsed::default();
        used.art(&n);
        used.patterns
    }

    /// The same tile is kept once, by its size and art and not by its name, and a tile that paints
    /// with another keeps painting with it under its new name.
    #[test]
    fn a_tile_is_kept_once_under_a_name_of_its_own() {
        let (mut parts, mut names) = (PlacedParts::default(), ShownNames::default());
        let red = || Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let first = parts.read(&pdf(vec![pattern("Pattern 1", 2.0, red()), pattern("Pattern 2", 4.0, paint_of("Pattern 1"))]), &None, &mut names);
        assert_eq!(first.objects(), 2);
        assert_eq!(renamed(&first, "Pattern 1"), HashSet::from(["Placed Pattern".to_string()]));
        assert_eq!(renamed(&first, "Pattern 2"), HashSet::from(["Placed Pattern 2".to_string()]));
        parts.keep(first);

        let again = vec![pattern("Pattern 1", 3.0, red()), pattern("Pattern 2", 2.0, red()), pattern("Pattern 3", 4.0, paint_of("Pattern 2"))];
        let second = parts.read(&pdf(again), &None, &mut names);
        assert_eq!(second.objects(), 1, "only the tile of another size is new");
        assert_eq!(renamed(&second, "Pattern 1"), HashSet::from(["Placed Pattern 3".to_string()]));
        assert_eq!(renamed(&second, "Pattern 2"), HashSet::from(["Placed Pattern".to_string()]));
        assert_eq!(renamed(&second, "Pattern 3"), HashSet::from(["Placed Pattern 2".to_string()]));
        parts.keep(second);

        // Those the art paints with come out, with those in their tiles before them.
        let mut used = PaintsUsed::default();
        used.paint(&paint_of("Placed Pattern 2"));
        let taken = parts.take_patterns(&mut used, &mut Document::new(10.0, 10.0));
        assert_eq!(taken.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Placed Pattern", "Placed Pattern 2"]);
        let mut inner = PaintsUsed::default();
        taken.iter().skip(1).flat_map(|p| &p.art).for_each(|n| inner.art(n));
        assert_eq!(inner.patterns, HashSet::from(["Placed Pattern".to_string()]));
        let ids: HashSet<u64> = taken.iter().flat_map(|p| &p.art).map(|n| n.id.0).collect();
        assert_eq!((ids.len(), ids.contains(&0)), (2, false), "the objects have ids of the document");
    }

    /// A pattern past the most of an import is left out, and what it paints is unpainted. The ones
    /// kept before it still serve the PDFs that have them, that one included.
    #[test]
    fn patterns_past_the_most_are_left_out() {
        let gray = |i: usize| Paint::solid(Color::gray(i as f32 / MAX_PATTERNS as f32));
        let (mut parts, mut names) = (PlacedParts::default(), ShownNames::default());
        let most: Vec<PatternDef> = (0..MAX_PATTERNS).map(|i| pattern(&format!("Pattern {i}"), 1.0 + i as f64, gray(i))).collect();
        let brought = parts.read(&pdf(most), &None, &mut names);
        assert!(!brought.patterns_left_out);
        parts.keep(brought);
        assert_eq!(parts.patterns.len(), MAX_PATTERNS);
        let more = parts.read(&pdf(vec![pattern("Other", 0.5, gray(0)), pattern("Known", 1.0, gray(0))]), &None, &mut names);
        assert!(more.patterns_left_out, "one more");
        assert_eq!((more.objects(), renamed(&more, "Other").len(), renamed(&more, "Known").len()), (0, 0, 1));
        let known = parts.read(&pdf(vec![pattern("Known", 1.0, gray(0))]), &None, &mut names);
        assert!(!known.patterns_left_out, "a tile kept before");
        assert_eq!((known.objects(), renamed(&known, "Known").len()), (0, 1));
        assert_eq!(parts.patterns.len(), MAX_PATTERNS);
    }

    /// An ink's long name is shortened as those of the file's colors are, so that the two match.
    #[test]
    fn a_long_ink_name_is_shortened() {
        let long = "x".repeat(obj::MAX_SWATCH_NAME + 1);
        let mut doc = Document::new(10.0, 10.0);
        doc.swatches = vec![Swatch { name: long.clone(), paint: Paint::solid(Color::BLACK), global: true, spot: true }].into();
        let mut parts = PlacedParts::default();
        let brought = parts.read(&doc, &None, &mut ShownNames::default());
        parts.keep(brought);
        let names: Vec<Option<String>> = parts.inks.iter().map(|ink| Some(ink.name.clone())).collect();
        assert_eq!(names, [obj::short_swatch_name(&long)]);
    }

    /// Spot inks past the most are read unlinked, those of the same name and color as one kept stay
    /// linked, and an ink of that name in another color is another ink. A PDF that isn't kept leaves
    /// the last place to the next one.
    #[test]
    fn spot_inks_past_the_most_are_unlinked() {
        let inks = |inks: &[(String, Color)]| {
            let mut doc = Document::new(10.0, 10.0);
            doc.swatches.clear();
            for (name, color) in inks {
                doc.swatches.push(Swatch { name: name.clone(), paint: Paint::solid(*color), global: true, spot: true });
            }
            doc
        };
        let link = |brought: &Brought, name: &str| {
            let mut n = filled(1, Paint::Solid { color: Color::BLACK, swatch: Some(name.into()), tint: 1.0 });
            brought.rename(&mut n);
            let mut used = PaintsUsed::default();
            used.art(&n);
            used.links.into_iter().next()
        };
        let (cyan, magenta) = (Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::cmyk(0.0, 1.0, 0.0, 0.0));
        let (mut parts, mut names) = (PlacedParts::default(), ShownNames::default());
        let most: Vec<_> = (0..MAX_INKS - 1).map(|i| (format!("Ink {i}"), cyan)).collect();
        let brought = parts.read(&inks(&most), &None, &mut names);
        assert!(brought.all_inks);
        let own = link(&brought, "Ink 0");
        assert!(own.is_some());
        parts.keep(brought);

        let left_out = parts.read(&inks(&[("Left out".into(), cyan)]), &None, &mut names);
        assert!(left_out.all_inks && link(&left_out, "Left out").is_some());
        drop(left_out);
        assert_eq!(parts.inks.len(), MAX_INKS - 1, "the ink of a PDF that isn't kept");

        let other = parts.read(&inks(&[("Ink 0".into(), magenta)]), &None, &mut names);
        let another = link(&other, "Ink 0");
        assert!(another.is_some() && another != own, "{another:?} is not {own:?}");
        parts.keep(other);
        assert_eq!((parts.inks.len(), parts.inks_warning()), (MAX_INKS, None));

        let past = parts.read(&inks(&[("Ink 0".into(), cyan), ("Late".into(), cyan)]), &None, &mut names);
        assert!(!past.all_inks);
        assert_eq!((link(&past, "Ink 0"), link(&past, "Late")), (own, None));
        assert_eq!(parts.inks_warning(), None, "the PDF isn't kept yet");
        parts.keep(past);
        assert_eq!((parts.inks.len(), parts.inks_warning().is_some()), (MAX_INKS, true));
    }

    /// The plate of an ink past the most gets a number when a swatch of another color has its name, and
    /// not the name of another plate of the image. It keeps its name when no swatch has it, or a spot
    /// swatch in its color does.
    #[test]
    fn the_plate_of_an_ink_past_the_most_takes_no_other_colors_name() {
        use vectorcraft_doc::separated::{InkPlate, Separated};

        let spot = |name: &str| Swatch { name: name.into(), paint: Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)), global: true, spot: true };
        let with_inks = |swatches: Vec<Swatch>| {
            let mut doc = Document::new(10.0, 10.0);
            doc.swatches = swatches.into();
            doc
        };
        let (mut parts, mut names) = (PlacedParts::default(), ShownNames::default());
        let most = with_inks((0..MAX_INKS).map(|i| spot(&format!("Ink {i}"))).collect());
        let brought = parts.read(&most, &None, &mut names);
        parts.keep(brought);

        let inks = ["Ink 0", "Late", "Late 2"];
        let plates = inks.iter().map(|name| InkPlate { name: (*name).into(), cmyk: [0.0, 1.0, 0.0, 0.0], data: vec![100] }).collect();
        let image = ImageBlob::separated_tiff(&Separated::new(1, 1, plates).unwrap(), None, &[]).unwrap();
        let key = image.content_key();
        let mut past = with_inks(inks.map(spot).to_vec());
        past.images.insert(key.clone(), image);
        let brought = parts.read(&past, &None, &mut names);
        assert!(!brought.all_inks);
        parts.keep(brought);

        // The swatch of "Ink 0" got a number.
        let link = parts.inks[0].link.clone();
        let swatches = HashMap::from([(link, "Ink 0 2".to_string())]);
        let (cyan, magenta) = (Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::cmyk(0.0, 1.0, 0.0, 0.0));
        let shown = |late: &[(&str, Option<Color>)]| {
            let mut images = past.images.clone();
            let own = [("Ink 0", Some(cyan)), ("Ink 0 2", Some(magenta))];
            let taken: HashMap<String, Option<Color>> = own.iter().chain(late).map(|(name, color)| ((*name).to_string(), *color)).collect();
            let keys = parts.name_plates(&swatches, &taken, &mut images);
            images[&keys[&key]].spot_plates().into_iter().map(|(name, _)| name).collect::<Vec<_>>()
        };
        assert_eq!(shown(&[]), ["Ink 0 2", "Late", "Late 2"]);
        assert_eq!(shown(&[("Late", Some(magenta))]), ["Ink 0 2", "Late", "Late 2"], "a spot swatch in the ink's color");
        assert_eq!(shown(&[("Late", Some(cyan))]), ["Ink 0 2", "Late 3", "Late 2"], "one in another color");
        assert_eq!(shown(&[("Late", None)]), ["Ink 0 2", "Late 3", "Late 2"], "no spot swatch");
    }
}
