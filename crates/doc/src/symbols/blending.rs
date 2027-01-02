//! Blending in art that objects show by name: whether it reaches the art below a symbol instance, an
//! inline graphic, a placed document or a stroke with a brush ([`Node::blends_through_in`]). The tile
//! of a pattern is drawn as a picture of its own, so blending in it reaches nothing below the paint.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};

use serde::Deserialize;
use serde_json::Value;
use vectorcraft_color::BlendMode;

use super::{Reads, SymbolBoxes};
use crate::overprint::{DiscardWhite, darken_overprints};
use crate::placed_document::{MAX_DEPTH, ReadDocument, reads_revision, uses_resources};
use crate::{AppearanceItem, Document, Node, NodeKind, PlacedDocument, StrokeLayer, TextObject, find_stored_brush};

#[cfg(test)]
thread_local! {
    /// How many objects of the art shown by name [`SymbolBoxes::own_art_blends`] has looked at on
    /// this thread.
    static OBJECTS_SEARCHED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The document's brushes in [`Document::unknown`], and the fields of a brush that hold its art.
const BRUSHES: &str = "brushes";
const BRUSH_ART: [&str; 6] = ["art", "side", "outer_corner", "inner_corner", "start", "end"];

/// What an object shows by name.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Shown {
    /// The art of the symbol of this name.
    Symbol(String),
    /// The art of the document's brush of this name.
    Brush(String),
    /// The art of the brush of this name in the file placed under the key
    /// ([`StrokeLayer::brush_placement`]).
    FileBrush(Arc<str>, String),
    /// The art of the file that a document prepared for output has mounted under this key
    /// ([`Document::prepared_placement`]).
    Mounted(String),
}

/// What a placed file is asked.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Asked {
    /// Whether its art blends.
    Art,
    /// Whether the art of its brush of this name blends.
    Brush(String),
    /// Whether the art of its brush of this name uses resources ([`SymbolBoxes::brush_uses_resources`]).
    BrushResources(String),
}

/// Identifies a placed file answer by document address, nesting depth, what is asked, overprint
/// settings (whether files are darkened, with Discard White Overprint, and on a brush plate) with
/// whether overprinting characters count and unread files do not, and the addresses of the brush check,
/// of the tile filter and of the file check, if any.
type FileAnswerKey = (usize, usize, Asked, ([bool; 3], [bool; 2]), [Option<usize>; 3]);

/// What [`SymbolBoxes::in_file`] found. Each answer comes with the document, held weakly so that
/// no other one takes its address, and with the [`reads_revision`] it holds for when it depends on
/// the files placed in that one.
type FileAnswers = HashMap<FileAnswerKey, (Weak<Document>, Option<u64>, bool)>;

thread_local! {
    static FILE_ANSWERS: RefCell<FileAnswers> = RefCell::default();
}

impl Node {
    /// Whether this object, its members left out, shows art that [`Self::blends_through`] leaves out
    /// and [`SymbolBoxes::shown_art_blends`] counts: that of a symbol, a placed document or a brush, and
    /// overprinting characters.
    pub fn shows_named_art(&self) -> bool {
        let by_kind = match &self.kind {
            NodeKind::SymbolInstance { .. } | NodeKind::PlacedDocument(_) => true,
            NodeKind::Text(t) => t.runs.iter().any(|r| r.inline.is_some()) || characters_overprint(t),
            _ => false,
        };
        by_kind || open_brushed_strokes(self).next().is_some() || brushed_strokes(self).any(|s| s.overprint)
    }
}

impl ReadDocument {
    /// Whether blending in this art reaches the art below a placed document that shows it, as
    /// [`SymbolBoxes::shown_art_blends`] counts it, but with every file placed in it that has not been read
    /// left out. `is_brush` is as in [`SymbolBoxes::with_brush_check`].
    pub fn art_blends(&self, is_brush: fn(&Value) -> bool) -> bool {
        let mut boxes = self.doc.symbol_boxes().with_brush_check(is_brush);
        boxes.skips_unread = true;
        boxes.read_art_blends(self)
    }
}

/// Whether a character fill or stroke of `t` that has a paint overprints. One that Discard White
/// Overprint knocks out counts too.
fn characters_overprint(t: &TextObject) -> bool {
    t.runs.iter().map(|r| &r.style).any(|s| (s.overprint_fill && !s.fill.is_none()) || (s.overprint_stroke && s.has_stroke()))
}

/// The strokes of `n`, those of its type path included, whose brush art is drawn straight onto the
/// art below. A stroke that is translucent or has a blend mode draws its brush art in an isolated
/// group, and counts by its own blend mode. A translucent stroke of a group or layer counts over several
/// shapes ([`Node::painted_member_shapes`]): it is a translucent group of opaque strokes there, which does
/// not isolate their brush art.
fn open_brushed_strokes(n: &Node) -> impl Iterator<Item = &StrokeLayer> {
    brushed_strokes(n).filter(move |s| s.opacity >= 1.0 || (n.paints_member_shapes() && s.opacity > 0.0 && n.painted_member_shapes() > 1))
}

/// The visible strokes of `n`, those of its type path included, with a brush and without a blend mode.
/// Those of a group or layer are left out when it has no shape to paint
/// ([`Node::painted_member_shapes`]). Containers other than groups, layers and compound paths do not draw
/// their strokes ([`Node::blends_through_with`]).
fn brushed_strokes(n: &Node) -> impl Iterator<Item = &StrokeLayer> {
    let members = n.is_container() && !n.paints_member_shapes() && !matches!(n.kind, NodeKind::Compound { .. });
    let type_path = match &n.kind {
        NodeKind::Text(t) => t.type_path_paint.as_deref(),
        _ => None,
    };
    let items = n.appearance.items.iter().chain(type_path.into_iter().flat_map(|a| &a.items));
    let strokes = items.filter(move |_| !members).filter_map(|i| match i {
        AppearanceItem::Stroke(s) if s.visible && s.brush.is_some() && s.blend == BlendMode::Normal => Some(s),
        _ => None,
    });
    strokes.filter(move |_| !n.paints_member_shapes() || n.painted_member_shapes() > 0)
}

/// The brush that `s` draws with.
fn shown_brush(s: &StrokeLayer) -> Option<Shown> {
    let name = s.brush.clone()?;
    Some(match &s.brush_placement {
        Some(key) => Shown::FileBrush(key.clone(), name),
        None => Shown::Brush(name),
    })
}

/// Finds the art of the brush named `name`, counting entries whose art reads and that pass
/// `is_brush` when a check is supplied ([`find_stored_brush`]).
fn brush_art(doc: &Document, name: &str, is_brush: Option<fn(&Value) -> bool>) -> Vec<Node> {
    let entries = doc.unknown.get(BRUSHES).and_then(Value::as_array);
    let read = |entry: &Value| stored_brush_art(entry).filter(|_| is_brush.is_none_or(|check| check(entry)));
    entries.and_then(|entries| find_stored_brush(entries, name, read)).unwrap_or_default()
}

/// Reads the stored brush art, including every tile of a Pattern brush. Returns `None` for an
/// unknown brush type or unreadable art. Only the type and art fields are read.
fn stored_brush_art(entry: &Value) -> Option<Vec<Node>> {
    let fields: &[&str] = match entry.get("type").and_then(Value::as_str)? {
        "scatter" | "art" => &BRUSH_ART[..1],
        "pattern" => &BRUSH_ART[1..],
        "calligraphic" | "bristle" => &[],
        _ => return None,
    };
    // The first field of each type is never empty. The other tiles of a Pattern brush can be.
    let art = fields.iter().enumerate().filter_map(|(i, field)| entry.get(*field).filter(|art| i == 0 || !art.is_null()));
    art.map(|art| Node::deserialize(art).ok()).collect()
}

/// Takes the brushes out of what brush art shows: the strokes in it are drawn without their own.
fn without_brushes(shows: &mut HashSet<Shown>) {
    shows.retain(|shown| matches!(shown, Shown::Symbol(_) | Shown::Mounted(_)));
}

impl SymbolBoxes<'_> {
    /// Makes these boxes count the overprinting fills and strokes in the files placed in the document
    /// as blending when `on`: Overprint Preview and Separations Preview draw them with Darken
    /// ([`crate::overprint::darken_overprints`]) as it draws each file, while the art of these boxes'
    /// own document, the symbols of the files mounted in it included, is in the blend modes it is drawn
    /// with. Overprinting characters count in all of it: both previews darken them as they draw them.
    pub fn with_darkened_files(mut self, on: bool) -> Self {
        self.darkens_files = on;
        self.blending.get_mut().clear();
        self.judging.get_mut().clear();
        self
    }

    /// Makes these boxes count overprinting brushed strokes as blending when `on`, for a document that
    /// is drawn on the print plate of another one, such as a file placed there. The boxes of the plate's
    /// own document count them already.
    pub fn with_brush_plate(mut self, on: bool) -> Self {
        self.brush_plate = on;
        self.blending.get_mut().clear();
        self
    }

    /// Makes these boxes count overprinting characters as blending when `on`, for a writer that draws
    /// them with Darken without the other settings that count them ([`Self::darkens_characters`]).
    pub fn with_darkened_characters(mut self, on: bool) -> Self {
        self.darkens_characters = on;
        self.blending.get_mut().clear();
        self
    }

    /// Whether overprinting characters count as blending: on a print plate and in the previews that
    /// show overprints ([`Self::darkened_overprints`]), and with [`Self::with_darkened_characters`].
    fn darkens_characters(&self) -> bool {
        self.darkens_characters || self.darkens_files || self.brush_plate
    }

    /// Uses `is_brush` to check which stored entries count when resolving brush names for blending.
    pub fn with_brush_check(mut self, is_brush: fn(&Value) -> bool) -> Self {
        self.is_brush = Some(is_brush);
        self.blending.get_mut().clear();
        self
    }

    /// Uses `drawn_tile` to take out of each brush tile what strokes do not draw of it before blending
    /// in the tile counts, for a caller that reports lost blend modes. It returns `None` for a tile that
    /// draws nothing. Without it that art counts too, which draws the same picture.
    pub fn with_drawn_tiles(mut self, drawn_tile: fn(&Document, &Node) -> Option<Node>) -> Self {
        self.drawn_tile = Some(drawn_tile);
        self.blending.get_mut().clear();
        self
    }

    /// Uses `draws_file` to leave out placed documents that are drawn without the art of their file, as a
    /// saved preview or not at all, for a caller that reports lost blend modes. It gets the document that
    /// holds the placed document and how many files that document is placed in. It is not asked about files
    /// that a document prepared for output has mounted. Without it, a file that has not been read counts as
    /// blending.
    pub fn with_drawn_files(mut self, draws_file: fn(&Document, &PlacedDocument, usize) -> bool) -> Self {
        self.draws_file = Some(draws_file);
        self.blending.get_mut().clear();
        self
    }

    /// The overprints that [`Self::shown_art_blends`] counts as blending although the art is stored
    /// without a blend mode: those in placed files ([`Self::with_darkened_files`]), whether Discard White
    /// Overprint leaves the white ones there out, and those of brushed strokes, on a print plate. Those
    /// of characters count with the first or the last.
    pub fn darkened_overprints(&self) -> [bool; 3] {
        [self.darkens_files, self.darkens_files && self.discards_white(), self.brush_plate]
    }

    /// Whether blending in the art that `n` shows by name reaches the art below `n` unless `n`
    /// isolates it: the art of the symbol of an instance, with the instance's overrides, that of the
    /// symbols of type's inline graphics, that of a placed document, and that of the brushes `n`'s
    /// strokes draw with. The overprints of [`Self::darkened_overprints`] count too, and overprinting
    /// characters where they are drawn with Darken, but for those of type with a blend mode of its own.
    /// False for every other object. Art counts as blending when whether it is drawn that way is not
    /// known here, which draws the same picture: that of an instance whose overrides take the symbol's
    /// blend modes away, of a placed document whose file has not been read (drawing it can read it, see
    /// [`Self::with_drawn_files`]), of a brush whose stroke has no paint, of an overprinting brushed
    /// stroke that knocks out on the plate, and of white characters, and white brushed strokes in a placed
    /// file, that Discard White Overprint knocks out.
    pub fn shown_art_blends(&self, n: &Node) -> bool {
        let mut shows = HashSet::new();
        self.named_art_blends(n, &mut shows) || shows.iter().any(|shown| self.art_blends(shown))
    }

    /// Whether the art that `n` shows by name blends, as far as `n` or the file it places tells by
    /// itself. When it is false, `shows` gets the symbols, brushes and mounted files whose art can make
    /// it true.
    fn named_art_blends(&self, n: &Node, shows: &mut HashSet<Shown>) -> bool {
        match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => {
                if self.overrides_blend(n, symbol) {
                    return true;
                }
                shows.insert(Shown::Symbol(symbol.clone()));
            }
            NodeKind::Text(t) if self.darkens_characters() && n.blend == BlendMode::Normal && characters_overprint(t) => return true,
            NodeKind::Text(t) => shows.extend(t.runs.iter().filter_map(|r| r.inline.as_ref()).map(|g| Shown::Symbol(g.symbol.clone()))),
            NodeKind::PlacedDocument(p) if self.doc.prepared_placement(&p.key) => {
                shows.insert(Shown::Mounted(p.key.clone()));
            }
            NodeKind::PlacedDocument(p) => return self.placed_art_blends(p),
            _ => {}
        }
        // Such a stroke blends its brush art with the plate whatever its opacity.
        if self.brush_plate && brushed_strokes(n).any(|s| s.overprint) {
            return true;
        }
        shows.extend(open_brushed_strokes(n).filter_map(shown_brush));
        false
    }

    /// Whether blending in `art`, a tile of a brush that a stroke of this document draws with, reaches
    /// the art below the stroke, as [`Self::shown_art_blends`] counts the tiles of a brush.
    pub fn brush_tile_blends(&self, art: &Node) -> bool {
        let mut shows = HashSet::new();
        self.tile_blends(art, &mut shows) || shows.iter().any(|shown| self.art_blends(shown))
    }

    /// [`Self::root_blends`] of `art`, a tile of a brush, as strokes draw it
    /// ([`Self::with_drawn_tiles`]).
    fn tile_blends(&self, art: &Node, shows: &mut HashSet<Shown>) -> bool {
        let drawn = match self.drawn_tile {
            Some(drawn_tile) => drawn_tile(self.doc, art).map(Cow::Owned),
            None => Some(Cow::Borrowed(art)),
        };
        let blends = drawn.is_some_and(|art| self.root_blends(&art, shows));
        without_brushes(shows);
        blends
    }

    /// Whether blending in the art of the file placed as `p`, which this document has not mounted,
    /// reaches the art below it. Exact drawing, raster export's too, and the PDF and SVG writers draw
    /// that art straight onto the page. The bitmap that shows a placed document on screen is a picture
    /// of its own, in which that art blends with nothing below it: a group around it draws the same
    /// picture whatever the answer is.
    fn placed_art_blends(&self, p: &PlacedDocument) -> bool {
        self.reads_files.set(true);
        if self.draws_file.is_some_and(|draws_file| !draws_file(self.doc, p, self.file_depth)) {
            return false;
        }
        let read = p.art_read(Some(self.doc)).0;
        let not_read = read.as_ref().is_none_or(|read| read.preview) && self.doc.images.contains_key(&p.key);
        (not_read && !self.skips_unread) || read.is_some_and(|read| self.read_art_blends(&read))
    }

    /// [`Self::placed_art_blends`] of a file read as `read`.
    fn read_art_blends(&self, read: &ReadDocument) -> bool {
        self.in_file(&read.doc, Asked::Art, |file| {
            let mut shows = HashSet::new();
            file.root_blends(&file.darkened(&read.art), &mut shows) || shows.iter().any(|shown| file.art_blends(shown))
        })
    }

    /// `art`, which this document holds, as it is drawn: in the boxes of a placed file that count
    /// overprints ([`Self::with_darkened_files`]), with those that Discard White Overprint leaves
    /// ([`Self::discards_white`]) drawn with Darken. The marks of its brush decide for every white stroke
    /// that has one.
    fn darkened<'n>(&self, art: &'n Arc<Node>) -> Cow<'n, Arc<Node>> {
        if self.file_depth == 0 || !self.darkens_files || !art.has_overprint() {
            return Cow::Borrowed(art);
        }
        let mut art = art.clone();
        darken_overprints(&mut art, &DiscardWhite::in_file(self.discards_white(), self.doc), &self.doc.images, &|_, _| true);
        Cow::Owned(art)
    }

    /// Discard White Overprint (Document Setup) of the document that is drawn: this one, or the
    /// outermost one it is placed in, whose output the setting is for.
    fn discards_white(&self) -> bool {
        self.host_discards_white.unwrap_or(self.doc.setup.discard_white_overprint)
    }

    /// `answer` in the boxes of `doc`, the document of a file placed in this one, or false for a file
    /// placed too deep to be drawn ([`MAX_DEPTH`]). The answer to what is `asked` about `doc` is kept
    /// on this thread for as long as it holds ([`FileAnswers`]).
    fn in_file(&self, doc: &Arc<Document>, asked: Asked, answer: impl FnOnce(&SymbolBoxes) -> bool) -> bool {
        self.reads_files.set(true);
        if self.file_depth >= MAX_DEPTH {
            return false;
        }
        let rules =
            [self.is_brush.map(|check| check as usize), self.drawn_tile.map(|drawn| drawn as usize), self.draws_file.map(|draws| draws as usize)];
        let counted = (self.darkened_overprints(), [self.darkens_characters, self.skips_unread]);
        let key = (Arc::as_ptr(doc) as usize, self.file_depth, asked, counted, rules);
        let revision = reads_revision();
        let holds = |at: Option<u64>| at.is_none_or(|at| at == revision);
        let known = FILE_ANSWERS.with_borrow(|kept| kept.get(&key).filter(|(_, at, _)| holds(*at)).map(|(_, _, blends)| *blends));
        if let Some(blends) = known {
            return blends;
        }
        let _reads = doc.use_prepared_placed_reads();
        let mut file = doc.symbol_boxes().with_darkened_files(self.darkens_files);
        file.is_brush = self.is_brush;
        file.drawn_tile = self.drawn_tile;
        file.draws_file = self.draws_file;
        file.brush_plate |= self.brush_plate;
        file.darkens_characters = self.darkens_characters;
        file.skips_unread = self.skips_unread;
        file.host_discards_white = Some(self.discards_white());
        file.file_depth = self.file_depth + 1;
        let blends = answer(&file);
        let at = file.reads_files.get().then_some(revision);
        FILE_ANSWERS.with_borrow_mut(|kept| {
            // Not at every answer: each search goes through all of the kept ones.
            if kept.len().is_power_of_two() {
                kept.retain(|_, (doc, at, _)| doc.strong_count() > 0 && holds(*at));
            }
            kept.insert(key, (Arc::downgrade(doc), at, blends));
        });
        blends
    }

    /// Whether the overrides of instance `inst` of the symbol named `name` add a blend mode to its art:
    /// one of its own, or paint on a fill or stroke that has one or on overprinting characters that are
    /// drawn with Darken ([`Self::shown_art_blends`]). Where overprints are drawn with Darken, any
    /// instance that changes the colors of overprinting art counts, also by its stain: the color that
    /// it gives a white that Discard White Overprint knocks out darkens.
    pub fn overrides_blend(&self, inst: &Node, name: &str) -> bool {
        let Some(art) = self.symbol_art(name) else { return false };
        if crate::symbol_overrides::recolors_art(inst) && self.judges_overprints(name, art) {
            return true;
        }
        let overrides = &inst.extras().symbol_overrides;
        !overrides.is_empty() && crate::symbol_overrides::adds_blend(&self.darkened(art), overrides, self.darkens_characters())
    }

    /// Whether `art`, the art of the symbol named `name`, or that of a symbol it shows at any depth, has
    /// overprints that are drawn with Darken, each by the paint that an instance gives it: in the boxes of a
    /// document prepared for a preview of overprints or for output that simulates them, and in those of a file
    /// placed in it ([`Self::with_darkened_files`]). The art of a symbol is searched once for these boxes.
    fn judges_overprints(&self, name: &str, art: &Node) -> bool {
        self.note(Reads::Symbols);
        if let Some(known) = self.judging.borrow().get(name) {
            return *known;
        }
        let judges = self.finds_judged_overprints(art);
        self.judging.borrow_mut().insert(name.to_owned(), judges);
        judges
    }

    fn finds_judged_overprints(&self, art: &Node) -> bool {
        let file_darkens = self.file_depth > 0 && self.darkens_files;
        let mut seen: HashSet<&str> = HashSet::new();
        let mut next = vec![art];
        while let Some(art) = next.pop() {
            if art.extras().overprint_judge.is_some() || (file_darkens && art.has_overprint()) {
                return true;
            }
            art.walk(&mut |n| {
                if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
                    && seen.insert(symbol)
                {
                    next.extend(self.symbol_art(symbol).map(Arc::as_ref));
                }
            });
        }
        false
    }

    /// Whether blending in the art of `shown`, or in the art of the symbols, brushes and mounted files
    /// that art shows at any depth, reaches the art below an object that shows it, the overrides of an
    /// instance left out. The art of each of them is searched once for these boxes, however much art
    /// shows it and also when symbols hold each other or a brush draws itself.
    fn art_blends(&self, shown: &Shown) -> bool {
        self.note(Reads::Symbols);
        if let Some(known) = self.blending.borrow().get(shown) {
            return *known;
        }
        // What is reached so far, the ones whose art shows each of them, and those that blend.
        let mut found: HashMap<Shown, bool> = HashMap::new();
        let mut shown_in: HashMap<Shown, Vec<Shown>> = HashMap::new();
        let mut blending = Vec::new();
        let mut to_search = vec![shown.clone()];
        while let Some(shown) = to_search.pop() {
            if found.contains_key(&shown) {
                continue;
            }
            found.insert(shown.clone(), false);
            let known = self.blending.borrow().get(&shown).copied();
            let mut shows = HashSet::new();
            if known.unwrap_or_else(|| self.search(&shown, &mut shows)) {
                blending.push(shown);
                continue;
            }
            for inner in shows {
                shown_in.entry(inner.clone()).or_default().push(shown.clone());
                to_search.push(inner);
            }
        }
        // Art that shows one that blends does too.
        while let Some(shown) = blending.pop() {
            blending.extend(shown_in.remove(&shown).unwrap_or_default());
            found.insert(shown, true);
        }
        let blends = found.get(shown).is_some_and(|blends| *blends);
        self.blending.borrow_mut().extend(found);
        blends
    }

    /// Whether the art of `shown` blends by itself. When it is false, `shows` holds the symbols,
    /// brushes and mounted files whose art can make it true.
    fn search(&self, shown: &Shown, shows: &mut HashSet<Shown>) -> bool {
        match shown {
            Shown::Symbol(name) => self.symbol_art(name).is_some_and(|art| self.root_blends(&self.darkened(art), shows)),
            // A mounted file that could not be read draws nothing.
            Shown::Mounted(key) => {
                let darkened = self.darkens_files.then(|| self.discards_white());
                self.doc.mounted_file_art(key, darkened).is_some_and(|art| self.root_blends(&art, shows))
            }
            Shown::Brush(name) => brush_art(self.doc, name, self.is_brush).iter().any(|art| self.tile_blends(art, shows)),
            Shown::FileBrush(key, name) => {
                let Some(file) = self.doc.placed_brush_owner(key) else { return false };
                let own = name;
                let name = self.doc.mounted_brush_art(key, name).map_or(name.as_str(), |(stored, _)| stored);
                // The document's own brush of that name can take the place of one that needs resources.
                if !self.doc.holds_placed_resources(key)
                    && self.in_file(&file, Asked::BrushResources(name.to_owned()), |file| file.brush_uses_resources(name))
                {
                    shows.insert(Shown::Brush(own.clone()));
                }
                self.in_file(&file, Asked::Brush(name.to_owned()), |file| file.art_blends(&Shown::Brush(name.to_owned())))
            }
        }
    }

    /// Whether the art of the document's brush named `name` uses images, patterns, symbols or placed
    /// files, without the fills of open paths that the document hides.
    fn brush_uses_resources(&self, name: &str) -> bool {
        let doc = self.doc;
        brush_art(doc, name, self.is_brush).iter().any(|art| {
            let drawn = if doc.hides_open_fills() { doc.piece_with_open_fills_hidden(art) } else { Cow::Borrowed(art) };
            uses_resources(&drawn)
        })
    }

    /// [`Self::own_art_blends`] of `art`, the root of art shown by name, with its own blend mode and
    /// isolation. It is drawn whatever its visibility.
    fn root_blends(&self, art: &Node, shows: &mut HashSet<Shown>) -> bool {
        art.blend != BlendMode::Normal || (!art.isolate && self.own_art_blends(art, shows))
    }

    /// [`Node::blends_through`] of `n`, an object of art shown by name, with the overrides of the
    /// instances and the placed documents in it. When it is false, `shows` holds the symbols, brushes
    /// and mounted files whose art can make it true.
    fn own_art_blends(&self, n: &Node, shows: &mut HashSet<Shown>) -> bool {
        #[cfg(test)]
        OBJECTS_SEARCHED.with(|c| c.set(c.get() + 1));
        n.blends_through_with(&mut |c| self.own_art_blends(c, shows)) || self.named_art_blends(n, shows)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft_geom::{Affine, Rect, shapes};
    use vectorcraft_color::{Color, Paint};

    use super::*;
    use crate::placed_document::prime;
    use crate::{Appearance, Document, InlineArt, Symbol, SymbolOverride, TextObject, TextRun};

    fn square(d: &mut Document, blend: BlendMode) -> Node {
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let mut n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look);
        n.blend = blend;
        n
    }

    fn group(d: &mut Document, members: Vec<Node>) -> Node {
        Node::group(d.alloc_id(), members.into_iter().map(Arc::new).collect())
    }

    fn instance(d: &mut Document, name: &str) -> Node {
        Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY })
    }

    /// Symbol `name` holding `members` in a group.
    fn symbol(d: &mut Document, name: &str, members: Vec<Node>) {
        let art = Arc::new(group(d, members));
        d.symbols.push(Symbol { dynamic: true, name: name.into(), art });
    }

    fn searched(run: impl FnOnce()) -> usize {
        let before = OBJECTS_SEARCHED.with(std::cell::Cell::get);
        run();
        OBJECTS_SEARCHED.with(std::cell::Cell::get) - before
    }

    /// A group around an instance blends through where the group with the symbol's art itself does.
    #[test]
    fn instances_blend_through_as_their_symbols_art_does() {
        let mut d = Document::new(100.0, 100.0);
        let (plain, multiply) = (square(&mut d, BlendMode::Normal), square(&mut d, BlendMode::Multiply));
        let mut hidden = multiply.clone();
        hidden.visible = false;
        let mut inside = group(&mut d, vec![multiply.clone()]);
        symbol(&mut d, "Blends inside", vec![inside.clone()]);
        inside.isolate = true;
        for (name, member) in [("Plain", plain), ("Blends", multiply), ("Hidden", hidden), ("Isolated", inside)] {
            symbol(&mut d, name, vec![member]);
        }
        for (name, blends) in [("Plain", false), ("Blends", true), ("Hidden", false), ("Isolated", false), ("Blends inside", true)] {
            let shown = instance(&mut d, name);
            let around = group(&mut d, vec![shown.clone()]);
            let art = d.symbol(name).unwrap().art.clone();
            assert_eq!(art.blends_through(), blends, "{name}: its art");
            let nested = format!("Holds {name}");
            symbol(&mut d, &nested, vec![shown.clone()]);
            let deeper = instance(&mut d, &nested);
            let boxes = d.symbol_boxes();
            assert_eq!(shown.blends_through_in(&boxes), blends, "{name}");
            assert_eq!(around.blends_through_in(&boxes), blends, "{name} in a group");
            assert_eq!(deeper.blends_through_in(&boxes), blends, "{name} in another symbol");
            assert!(!around.blends_through(), "{name}: the art is left out without the symbols");
        }
        let mut alone = instance(&mut d, "Blends");
        alone.isolate = true;
        let around = group(&mut d, vec![alone]);
        assert!(!around.blends_through_in(&d.symbol_boxes()), "an instance that isolates");
        let missing = instance(&mut d, "Missing");
        assert!(!missing.blends_through_in(&d.symbol_boxes()), "no such symbol");
    }

    /// The root of a symbol's art counts as its instances draw it: with its own blend mode and
    /// isolation, and shown when it is hidden.
    #[test]
    fn instances_blend_through_as_the_root_of_the_art_says() {
        let mut d = Document::new(100.0, 100.0);
        let mut root = square(&mut d, BlendMode::Multiply);
        root.visible = false;
        d.symbols.push(Symbol { dynamic: false, name: "Root".into(), art: Arc::new(root) });
        let blending = square(&mut d, BlendMode::Multiply);
        let mut isolated = group(&mut d, vec![blending]);
        isolated.isolate = true;
        d.symbols.push(Symbol { dynamic: false, name: "Isolated root".into(), art: Arc::new(isolated) });
        for (name, blends) in [("Root", true), ("Isolated root", false)] {
            let n = instance(&mut d, name);
            assert_eq!(n.blends_through_in(&d.symbol_boxes()), blends, "{name}");
        }
    }

    #[test]
    fn inline_graphics_blend_through_as_their_symbols_art_does() {
        let mut d = Document::new(100.0, 100.0);
        for (name, blend) in [("Plain", BlendMode::Normal), ("Blends", BlendMode::Screen)] {
            let art = square(&mut d, blend);
            symbol(&mut d, name, vec![art]);
            let mut t = TextObject::point((10.0, 40.0).into(), "A", Default::default());
            t.runs.push(TextRun::inline(InlineArt::new(name), Default::default()));
            let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
            let around = group(&mut d, vec![text.clone()]);
            symbol(&mut d, &format!("Holds {name}"), vec![text]);
            let deeper = instance(&mut d, &format!("Holds {name}"));
            let blends = blend != BlendMode::Normal;
            assert_eq!(around.blends_through_in(&d.symbol_boxes()), blends, "{name}");
            assert_eq!(deeper.blends_through_in(&d.symbol_boxes()), blends, "{name} in another symbol");
        }
    }

    /// An override that adds a blend mode, or paints a fill or stroke that has one, makes the instance
    /// blend through, also on the stroke of a group that has a shape to paint. One on an object of a group
    /// that isolates or is hidden does not.
    #[test]
    fn overrides_can_make_an_instance_blend_through() {
        let mut d = Document::new(100.0, 100.0);
        let plain = square(&mut d, BlendMode::Normal);
        let mut unpainted = square(&mut d, BlendMode::Normal);
        let fill = unpainted.appearance.fill_mut().unwrap();
        (fill.paint, fill.blend) = (Paint::None, BlendMode::Multiply);
        let mut isolated = group(&mut d, vec![plain.clone(), unpainted.clone()]);
        isolated.isolate = true;
        let mut hidden = group(&mut d, vec![plain.clone()]);
        hidden.visible = false;
        let mark = instance(&mut d, "Mark");
        let [stroked, empty] = [plain.clone(), mark].map(|member| {
            let mut n = group(&mut d, vec![member]);
            let stroke = StrokeLayer { blend: BlendMode::Multiply, ..StrokeLayer::new(Paint::None, 0.0) };
            n.appearance = Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Default::default() }.into();
            n
        });
        symbol(&mut d, "S", vec![plain.clone(), unpainted, isolated, hidden, stroked, empty]);
        symbol(&mut d, "Mark", vec![plain]);

        let blend = |path: Vec<u32>, blend| SymbolOverride { path, blend: Some(blend), ..Default::default() };
        let fill = |path: Vec<u32>, paint| SymbolOverride { path, fill: Some(paint), ..Default::default() };
        let stroke = |path: Vec<u32>, paint| SymbolOverride { path, stroke: Some(paint), ..Default::default() };
        let red = Paint::solid(Color::rgb8(255, 0, 0));
        let cases = [
            ("a blend mode", blend(vec![0], BlendMode::Multiply), true),
            ("Normal", blend(vec![0], BlendMode::Normal), false),
            ("the root's blend mode", blend(vec![], BlendMode::Multiply), true),
            ("a blend mode on the group that isolates", blend(vec![2], BlendMode::Multiply), true),
            ("a blend mode in the group that isolates", blend(vec![2, 0], BlendMode::Multiply), false),
            ("a blend mode in the hidden group", blend(vec![3, 0], BlendMode::Multiply), false),
            ("a blend mode on no object", blend(vec![9], BlendMode::Multiply), false),
            ("paint for a plain fill", fill(vec![0], red.clone()), false),
            ("paint for a fill that multiplies", fill(vec![1], red.clone()), true),
            ("no paint for that fill", fill(vec![1], Paint::None), false),
            ("paint for one in the group that isolates", fill(vec![2, 1], red.clone()), false),
            ("paint for a group's own stroke that multiplies", stroke(vec![4], red.clone()), true),
            ("no paint for that stroke", stroke(vec![4], Paint::None), false),
            ("a fill for that group", fill(vec![4], red.clone()), false),
            ("paint for such a stroke of a group without a shape", stroke(vec![5], red), false),
        ];
        for (what, change, blends) in cases {
            let mut n = instance(&mut d, "S");
            n.extras_mut().symbol_overrides = vec![change];
            let drawn = crate::symbol_overrides::instance_art(&d.symbols[0].art, &n);
            assert_eq!(drawn.blend != BlendMode::Normal || drawn.blends_through(), blends, "{what}: the art it draws");
            let around = group(&mut d, vec![n]);
            assert_eq!(around.blends_through_in(&d.symbol_boxes()), blends, "{what}");
        }
    }

    /// Symbols that hold each other are searched once each, and all of them blend when one does.
    #[test]
    fn symbols_that_hold_each_other_are_searched_once() {
        for blend in [BlendMode::Normal, BlendMode::Multiply] {
            let mut d = Document::new(100.0, 100.0);
            for (name, holds) in [("A", "B"), ("B", "C"), ("C", "A")] {
                let held = instance(&mut d, holds);
                symbol(&mut d, name, vec![held]);
            }
            // In the art of the last symbol reached from A.
            let member = square(&mut d, blend);
            let holder = (*d.symbols[2].art).clone();
            let art = group(&mut d, vec![holder, member]);
            d.symbols[2].art = Arc::new(art);
            let instances: Vec<Node> = ["A", "B", "C"].map(|name| instance(&mut d, name)).into();
            let boxes = d.symbol_boxes();
            let objects = searched(|| {
                for n in &instances {
                    assert_eq!(n.blends_through_in(&boxes), blend != BlendMode::Normal, "{:?} with {blend:?}", n.kind);
                }
            });
            // Two objects in A and in B, and four in C. The square's own blend mode is read from C.
            let read = if blend == BlendMode::Normal { 8 } else { 7 };
            assert_eq!(objects, read, "{blend:?}");
        }
    }

    /// Each symbol's art is searched once, though it holds the one below it twice.
    #[test]
    fn nested_symbols_are_searched_once_each() {
        let mut d = Document::new(100.0, 100.0);
        let art = square(&mut d, BlendMode::Normal);
        symbol(&mut d, "S 0", vec![art]);
        for i in 1..200 {
            let below = format!("S {}", i - 1);
            let twice = vec![instance(&mut d, &below), instance(&mut d, &below)];
            symbol(&mut d, &format!("S {i}"), twice);
        }
        let top = instance(&mut d, "S 199");
        let boxes = d.symbol_boxes();
        // The group and its members: two objects in the lowest symbol and three in each other one.
        assert_eq!(searched(|| assert!(!top.blends_through_in(&boxes))), 2 + 199 * 3);
        assert_eq!(searched(|| assert!(!top.blends_through_in(&boxes))), 0, "asked again");
    }

    fn placed(d: &mut Document, key: &str) -> (PlacedDocument, Node) {
        let p = PlacedDocument {
            link: crate::LinkInfo::new("/art/card.vectorcraft"),
            key: key.into(),
            bounding: false,
            page_box: Default::default(),
            width: 10.0,
            height: 10.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        (p.clone(), Node::new(d.alloc_id(), NodeKind::PlacedDocument(Box::new(p))))
    }

    /// The file `p` as the documents that show it hold it.
    fn stored(p: &PlacedDocument) -> crate::ImageBlob {
        crate::ImageBlob::new("application/json", p.key.as_bytes().to_vec())
    }

    /// The file `p`, which `d` holds, reads as `file` showing `art`, from here on.
    fn read_as(d: &mut Document, p: &PlacedDocument, file: Document, art: Node) {
        let blob = stored(p);
        prime(p, blob.bytes.clone(), (file, art, Rect::new(0.0, 0.0, 10.0, 10.0)));
        d.images.insert(p.key.clone(), blob);
    }

    /// Adds a brush named `name` with `art` in its field `field`: a Scatter brush for "art", and else a
    /// Pattern brush.
    fn brush(d: &mut Document, name: &str, field: &str, art: &Node) {
        let kind = if field == "art" { "scatter" } else { "pattern" };
        let mut entry = serde_json::Map::new();
        entry.insert("name".into(), name.into());
        entry.insert("type".into(), kind.into());
        entry.insert(field.into(), serde_json::to_value(art).unwrap());
        let brushes = d.unknown.entry(BRUSHES).or_insert_with(|| Value::Array(vec![]));
        brushes.as_array_mut().unwrap().push(Value::Object(entry));
    }

    /// A line with a stroke that draws with the brush named `name`.
    fn brushed(d: &mut Document, name: &str) -> Node {
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        look.stroke_mut().unwrap().brush = Some(name.into());
        Node::path(d.alloc_id(), shapes::line((0.0, 0.0).into(), (10.0, 0.0).into()), look)
    }

    /// A placed document blends through as the art of its file does, that of the symbols and files in
    /// it included, unless it isolates.
    #[test]
    fn placed_documents_blend_through_as_the_art_of_their_file_does() {
        for blend in [BlendMode::Normal, BlendMode::Multiply] {
            let blends = blend != BlendMode::Normal;
            let mut d = Document::new(100.0, 100.0);
            let mut file = Document::new(10.0, 10.0);
            let art = square(&mut file, blend);
            symbol(&mut file, "Mark", vec![art]);
            let mark = instance(&mut file, "Mark");
            let art = group(&mut file, vec![mark]);
            let (p, inside) = placed(&mut d, &format!("blending-inner {blend:?}"));
            read_as(&mut d, &p, file, art);
            let mut outer = Document::new(10.0, 10.0);
            outer.images.insert(p.key.clone(), stored(&p));
            let art = group(&mut outer, vec![inside.clone()]);
            let (p, around) = placed(&mut d, &format!("blending-outer {blend:?}"));
            read_as(&mut d, &p, outer, art);
            for (what, n) in [("a file", inside), ("a file in a file", around)] {
                symbol(&mut d, what, vec![n.clone()]);
                let shown = instance(&mut d, what);
                let mut isolated = n.clone();
                isolated.isolate = true;
                let groups = [group(&mut d, vec![n]), group(&mut d, vec![shown]), group(&mut d, vec![isolated])];
                let boxes = d.symbol_boxes();
                assert!(!groups[0].blends_through(), "{what}: the art is left out without the document");
                assert_eq!(groups.map(|g| g.blends_through_in(&boxes)), [blends, blends, false], "{what}, {blend:?}");
            }
        }
    }

    /// A placed document whose file has not been read counts as blending: its art is not known. One
    /// without a file or a preview draws nothing.
    #[test]
    fn a_file_that_is_not_read_yet_counts_as_blending() {
        let mut d = Document::new(100.0, 100.0);
        let (p, n) = placed(&mut d, "blending-not-read");
        assert!(!n.blends_through_in(&d.symbol_boxes()), "no file");
        d.images.insert(p.key.clone(), crate::ImageBlob::new("application/json", b"unread".to_vec()));
        assert!(n.blends_through_in(&d.symbol_boxes()), "not read yet");
        let mut around = d.clone();
        around.insert(Some(around.layers[0].id), 0, n.clone()).unwrap();
        // Without a preview, the file reads as nothing here.
        let prepared = crate::placed_document::with_previews(|| around.with_placed_art());
        assert!(prepared.prepared_placement(&p.key) && prepared.mounted_placement(&p).is_none(), "could not be read");
        assert!(!n.blends_through_in(&prepared.symbol_boxes()), "nothing is drawn of a file that could not be read");
        let mut file = Document::new(10.0, 10.0);
        let art = square(&mut file, BlendMode::Normal);
        read_as(&mut d, &p, file, art);
        assert!(!n.blends_through_in(&d.symbol_boxes()), "read");
    }

    /// The art read of a file blends as far as it is known: a file placed in it that is not read yet does
    /// not count, and its blending counts once it is read.
    #[test]
    fn the_art_read_of_a_file_blends_as_far_as_it_is_known() {
        let mut d = Document::new(100.0, 100.0);
        let (inner, inside) = placed(&mut d, "known-blending-inner");
        let mut outer = Document::new(10.0, 10.0);
        outer.images.insert(inner.key.clone(), stored(&inner));
        let art = group(&mut outer, vec![inside]);
        let (p, n) = placed(&mut d, "known-blending-outer");
        read_as(&mut d, &p, outer, art);
        assert!(n.blends_through_in(&d.symbol_boxes()), "a file that is not read counts");
        let blends = |d: &Document, p: &PlacedDocument| p.art_read(Some(d)).0.unwrap().art_blends(|_| true);
        assert!(!blends(&d, &p), "nothing that is read blends");
        let mut file = Document::new(10.0, 10.0);
        let art = square(&mut file, BlendMode::Multiply);
        read_as(&mut d, &inner, file, art);
        assert!(blends(&d, &p), "the file in it is read");
        assert!(blends(&d, &inner), "by itself");
        let [p, inner] = [&p, &inner].map(|p| p.art_read(Some(&d)).0.unwrap().places_files());
        assert_eq!((p, inner), (true, false), "which of them places a file");
    }

    /// A brushed stroke blends through as the brush's art does, whichever tile of the brush holds it.
    #[test]
    fn brushed_strokes_blend_through_as_the_art_of_their_brush_does() {
        for blend in [BlendMode::Normal, BlendMode::Multiply] {
            let blends = blend != BlendMode::Normal;
            for field in BRUSH_ART {
                let mut d = Document::new(100.0, 100.0);
                let art = square(&mut d, blend);
                let art = group(&mut d, vec![art]);
                brush(&mut d, "Brush", field, &art);
                let line = brushed(&mut d, "Brush");
                let children = vec![Arc::new(line.clone())];
                let mut compound = Node::new(d.alloc_id(), NodeKind::Compound { children, rule: Default::default() });
                compound.appearance = line.appearance.clone();
                symbol(&mut d, "Holder", vec![line.clone()]);
                let shown = instance(&mut d, "Holder");
                let around = group(&mut d, vec![line.clone()]);
                let boxes = d.symbol_boxes();
                assert!(!line.blends_through(), "{field}: the art is left out without the document");
                assert_eq!([line, compound, shown, around].map(|n| n.blends_through_in(&boxes)), [blends; 4], "{field}, {blend:?}");
            }
        }
    }

    /// A translucent stroke draws its brush art in an isolated group, and a hidden one draws none.
    /// Neither does the brush of a stroke in brush art, which is drawn without it.
    #[test]
    fn brush_art_that_does_not_reach_the_art_below_does_not_count() {
        let mut d = Document::new(100.0, 100.0);
        let art = square(&mut d, BlendMode::Multiply);
        brush(&mut d, "Brush", "art", &art);
        let line = brushed(&mut d, "Brush");
        let (mut translucent, mut hidden) = (line.clone(), line.clone());
        translucent.appearance.stroke_mut().unwrap().opacity = 0.5;
        hidden.appearance.stroke_mut().unwrap().visible = false;
        let missing = brushed(&mut d, "Missing");
        brush(&mut d, "Outer", "art", &line);
        let outer = brushed(&mut d, "Outer");
        let boxes = d.symbol_boxes();
        for (what, n, blends) in [
            ("opaque", line, true),
            ("translucent", translucent, false),
            ("hidden", hidden, false),
            ("no such brush", missing, false),
            ("a brush in brush art", outer, false),
        ] {
            assert_eq!(n.blends_through_in(&boxes), blends, "{what}");
        }
    }

    /// A fill or stroke of a group or layer blends as its blend mode or its brush art does, also when it is
    /// translucent. A group around it blends too, unless the first one isolates. One that is hidden, at no
    /// opacity, without a paint or without a weight does not count, and neither does one on a blend, which
    /// does not draw it.
    #[test]
    fn the_own_paint_of_a_group_blends_through() {
        let mut d = Document::new(100.0, 100.0);
        let art = square(&mut d, BlendMode::Multiply);
        brush(&mut d, "Brush", "art", &art);
        let plain = square(&mut d, BlendMode::Normal);
        let members = || vec![Arc::new(plain.clone()), Arc::new(plain.clone())];
        let mut layer = d.layers[0].kind.clone();
        let NodeKind::Layer { children, .. } = &mut layer else { panic!("a layer") };
        *children = members();
        let kinds = [
            ("a group", NodeKind::Group { children: members(), clip: false }, true),
            ("a layer", layer, true),
            ("a blend", NodeKind::Blend { children: members(), spec: Default::default() }, false),
        ];
        type Change = fn(&mut StrokeLayer);
        let changes: [(&str, Change, bool); 6] = [
            ("opaque", |_| {}, true),
            ("translucent", |s| s.opacity = 0.5, true),
            ("hidden", |s| s.visible = false, false),
            ("at no opacity", |s| s.opacity = 0.0, false),
            ("without a paint", |s| s.paint = Paint::None, false),
            ("without a weight", |s| s.width = 0.0, false),
        ];
        for brushed in [false, true] {
            for (container, kind, draws) in &kinds {
                for (what, change, counts) in changes {
                    let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
                    if brushed {
                        stroke.brush = Some("Brush".into());
                    } else {
                        stroke.blend = BlendMode::Multiply;
                    }
                    change(&mut stroke);
                    // A brush that draws nothing for a stroke counts, which draws the same picture.
                    let counts = counts || (brushed && matches!(what, "without a paint" | "without a weight"));
                    let mut n = Node::new(d.alloc_id(), kind.clone());
                    n.appearance = Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Default::default() }.into();
                    let around = group(&mut d, vec![n.clone()]);
                    let isolated = Node { isolate: true, ..n.clone() };
                    let isolated = group(&mut d, vec![isolated]);
                    let boxes = d.symbol_boxes();
                    let found = [&n, &around, &isolated].map(|n| n.blends_through_in(&boxes));
                    let blends = *draws && counts;
                    assert_eq!(found, [blends, blends, false], "{container}, {what}, with a brush: {brushed}");
                    assert_eq!(around.blends_through(), blends && !brushed, "{container}, {what}, without the document");
                }
            }
        }
    }

    /// A group that holds only a symbol instance has no shape to paint, so its stroke does not count. A
    /// translucent stroke over one shape draws its brush art in an isolated group, unless it overprints on a
    /// print plate. An effect can make more shapes of that one.
    #[test]
    fn the_own_paint_of_a_group_counts_by_the_shapes_it_paints() {
        let mut d = Document::new(100.0, 100.0);
        let art = square(&mut d, BlendMode::Multiply);
        brush(&mut d, "Brush", "art", &art);
        let shown = square(&mut d, BlendMode::Normal);
        d.symbols.push(Symbol { name: "Mark".into(), art: Arc::new(shown.clone()), dynamic: false });
        let instance = instance(&mut d, "Mark");
        let mut copied = shown.clone();
        copied.appearance.effects = vec![crate::Effect { id: "distort.transform".into(), params: serde_json::json!({"copies": 2}), visible: true }];
        let nested = group(&mut d, vec![shown.clone()]);
        // Whether a blend mode, an opaque brushed stroke, a translucent one and a translucent one that
        // overprints count on a print plate.
        for (what, member, counts) in [
            ("an instance", instance, [false, false, false, false]),
            ("a square", shown, [true, true, false, true]),
            ("a square in a group", nested, [true, true, false, true]),
            ("a square with an effect", copied, [true, true, true, true]),
        ] {
            let mut n = group(&mut d, vec![member]);
            let boxes = d.symbol_boxes().with_brush_plate(true);
            let found = [(false, 1.0, false), (true, 1.0, false), (true, 0.5, false), (true, 0.5, true)].map(|(brushed, opacity, overprint)| {
                let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
                (stroke.opacity, stroke.overprint) = (opacity, overprint);
                if brushed {
                    stroke.brush = Some("Brush".into());
                } else {
                    stroke.blend = BlendMode::Multiply;
                }
                n.appearance = Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Default::default() }.into();
                n.blends_through_in(&boxes)
            });
            assert_eq!(found, counts, "{what}");
        }
    }

    /// Of three brushes stored as "Ink" the later two are drawn as "Ink 2" and "Ink 3", or as "Ink 3" and
    /// "Ink 4" next to a brush stored as "Ink 2". Only the last of them multiplies. An entry of that name
    /// that is no brush takes no number.
    #[test]
    fn a_repeated_brush_name_finds_the_art_of_the_brush_with_its_number() {
        let mut d = Document::new(100.0, 100.0);
        d.unknown.insert(BRUSHES.into(), serde_json::json!([{ "name": "Ink", "type": "unknown" }]));
        for blend in [BlendMode::Normal, BlendMode::Normal, BlendMode::Multiply] {
            let art = square(&mut d, blend);
            brush(&mut d, "Ink", "art", &art);
        }
        let names = ["Ink", "Ink 1", "Ink 2", "Ink 3", "Ink 03", "Ink 4", "Other 3"];
        let strokes = names.map(|name| brushed(&mut d, name));
        let blending = |d: &Document| {
            let boxes = d.symbol_boxes();
            let blend = names.into_iter().zip(&strokes).filter(|(_, n)| n.blends_through_in(&boxes));
            blend.map(|(name, _)| name).collect::<Vec<_>>()
        };
        assert_eq!(blending(&d), ["Ink 3"]);
        let art = square(&mut d, BlendMode::Normal);
        brush(&mut d, "Ink 2", "art", &art);
        assert_eq!(blending(&d), ["Ink 4"], "with an Ink 2 stored");
    }

    /// A rejected entry takes no number from the brushes stored under the same name.
    #[test]
    fn a_brush_check_skips_rejected_entries_when_numbering_brushes() {
        let mut d = Document::new(100.0, 100.0);
        for blend in [BlendMode::Normal, BlendMode::Normal, BlendMode::Multiply] {
            let art = square(&mut d, blend);
            brush(&mut d, "Ink", "art", &art);
        }
        d.unknown.get_mut(BRUSHES).unwrap()[0]["scale"] = "invalid".into();
        let line = brushed(&mut d, "Ink 2");
        let boxes = d.symbol_boxes();
        assert!(!line.blends_through_in(&boxes));
        let boxes = boxes.with_brush_check(|entry| entry.get("scale").is_none_or(Value::is_number));
        assert!(line.blends_through_in(&boxes));
    }

    /// With a filter for brush tiles, the instance that it takes out of a tile and a tile at no opacity
    /// do not count, in the document's own brush and in that of a placed file.
    #[test]
    fn art_that_strokes_leave_out_of_a_brush_tile_does_not_count() {
        fn drawn(_: &Document, art: &Node) -> Option<Node> {
            let mut art = Some(art.clone()).filter(|art| art.opacity > 0.0)?;
            let left_out = |n: &Node| matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Left out");
            art.children_mut()?.retain(|c| !left_out(c));
            Some(art)
        }
        for (case, (name, opacity, blends)) in [("Kept", 1.0, true), ("Left out", 1.0, false), ("Kept", 0.0, false)].into_iter().enumerate() {
            let mut file = Document::new(10.0, 10.0);
            let stamp = square(&mut file, BlendMode::Multiply);
            symbol(&mut file, name, vec![stamp]);
            let members = vec![square(&mut file, BlendMode::Normal), instance(&mut file, name)];
            let mut tile = group(&mut file, members);
            tile.opacity = opacity;
            brush(&mut file, "Brush", "art", &tile);
            let line = brushed(&mut file, "Brush");
            let page = group(&mut file, vec![line.clone()]);
            let what = format!("{name} at {opacity}");
            let boxes = file.symbol_boxes();
            assert!(line.blends_through_in(&boxes) && boxes.brush_tile_blends(&tile), "{what}, without the filter");
            let boxes = boxes.with_drawn_tiles(drawn);
            assert_eq!([line.blends_through_in(&boxes), boxes.brush_tile_blends(&tile)], [blends; 2], "{what}");
            let mut d = Document::new(100.0, 100.0);
            let (p, shown) = placed(&mut d, &format!("blending-drawn-tiles {case}"));
            read_as(&mut d, &p, file.clone(), page);
            assert!(shown.blends_through_in(&d.symbol_boxes()), "{what}, in a file, without the filter");
            assert_eq!(shown.blends_through_in(&d.symbol_boxes().with_drawn_tiles(drawn)), blends, "{what}, in a file");
        }
    }

    /// A stroke of a placed file's art draws with the file's brush, or with the document's own brush
    /// of that name when the document does not hold what the file's brush needs.
    #[test]
    fn strokes_that_name_a_files_brush_blend_through_as_that_brush_does() {
        // Whether the file's brush multiplies and has a pattern, whether the document's own multiplies, and the answer.
        for (n, (in_file, pattern, own, blends)) in [
            (false, false, false, false),
            (true, false, false, true),
            (false, false, true, false),
            (false, true, true, true),
            (false, true, false, false),
        ]
        .into_iter()
        .enumerate()
        {
            let art = |d: &mut Document, multiplies| square(d, if multiplies { BlendMode::Multiply } else { BlendMode::Normal });
            let mut d = Document::new(100.0, 100.0);
            let mut file = Document::new(10.0, 10.0);
            let page = art(&mut file, false);
            let mut stamp = art(&mut file, in_file);
            if pattern {
                stamp.appearance.set_fill(crate::pattern::pattern_paint("Tile"));
            }
            brush(&mut file, "Brush", "art", &stamp);
            let stamp = art(&mut d, own);
            brush(&mut d, "Brush", "art", &stamp);
            let (p, _) = placed(&mut d, &format!("blending-file-brush {n}"));
            read_as(&mut d, &p, file, page);
            let mut line = brushed(&mut d, "Brush");
            line.appearance.stroke_mut().unwrap().brush_placement = Some(p.key.as_str().into());
            assert_eq!(line.blends_through_in(&d.symbol_boxes()), blends, "in the file {in_file}, with a pattern {pattern}, in the document {own}");
        }
    }

    /// The tile of a pattern is drawn as a picture of its own.
    #[test]
    fn blending_in_a_pattern_tile_does_not_count() {
        let mut d = Document::new(100.0, 100.0);
        let art = square(&mut d, BlendMode::Multiply);
        d.patterns.push(crate::pattern::PatternDef::new("Tile", vec![Arc::new(art)]));
        let mut n = square(&mut d, BlendMode::Normal);
        n.appearance.set_fill(crate::pattern::pattern_paint("Tile"));
        let around = group(&mut d, vec![n]);
        assert!(!around.blends_through_in(&d.symbol_boxes()));
    }

    /// A symbol and a brush that hold each other are searched once each, and a file that places
    /// itself once for each depth it is drawn at.
    #[test]
    fn art_that_shows_itself_is_searched_to_the_end() {
        for blend in [BlendMode::Normal, BlendMode::Multiply] {
            let blends = blend != BlendMode::Normal;
            let mut d = Document::new(100.0, 100.0);
            let (held, last) = (instance(&mut d, "Holder"), square(&mut d, blend));
            let art = group(&mut d, vec![held, last]);
            brush(&mut d, "Brush", "art", &art);
            let line = brushed(&mut d, "Brush");
            symbol(&mut d, "Holder", vec![line.clone()]);
            let holder = instance(&mut d, "Holder");
            for n in [line, holder] {
                let boxes = d.symbol_boxes();
                let objects = searched(|| assert_eq!(n.blends_through_in(&boxes), blends, "{:?}, {blend:?}", n.kind));
                // Two objects in the symbol, and three in the brush or two before the square's own blend mode.
                assert!((2..=5).contains(&objects), "{objects} objects, {blend:?}");
            }

            let mut file = Document::new(10.0, 10.0);
            let (p, inside) = placed(&mut file, &format!("blending-itself {blend:?}"));
            let last = square(&mut file, blend);
            let art = group(&mut file, vec![inside.clone(), last]);
            file.images.insert(p.key.clone(), stored(&p));
            read_as(&mut d, &p, file, art);
            let boxes = d.symbol_boxes();
            let objects = searched(|| assert_eq!(inside.blends_through_in(&boxes), blends, "a file, {blend:?}"));
            assert!((MAX_DEPTH..=3 * MAX_DEPTH).contains(&objects), "{objects} objects in a file, {blend:?}");
        }
    }

    /// The art of a file or a brush is searched once, however many objects show it.
    #[test]
    fn a_file_and_a_brush_are_searched_once_for_all_that_show_them() {
        let mut d = Document::new(100.0, 100.0);
        let mut file = Document::new(10.0, 10.0);
        let page = vec![square(&mut file, BlendMode::Normal), square(&mut file, BlendMode::Normal)];
        let art = group(&mut file, page);
        let (p, card) = placed(&mut d, "blending-many");
        read_as(&mut d, &p, file, art.clone());
        brush(&mut d, "Brush", "art", &art);
        let line = brushed(&mut d, "Brush");
        for n in [card, line] {
            let many = group(&mut d, vec![n; 200]);
            let boxes = d.symbol_boxes();
            assert_eq!(searched(|| assert!(!many.blends_through_in(&boxes))), 3, "the group and its squares");
        }
    }

    /// The overprints in a file, those in its symbols included, count in boxes that draw them with
    /// Darken, but for a white that Discard White Overprint of the document they are placed in knocks
    /// out, whatever the file's own setting. The answers of other boxes stay apart.
    #[test]
    fn overprints_in_a_file_count_in_boxes_that_darken_them() {
        for (what, cyan, discards, blends) in [
            ("cyan", 0.5, true, true),
            ("cyan in a symbol", 0.5, true, true),
            ("cyan from an override", 0.5, true, true),
            ("cyan from a stain over white", 0.5, true, true),
            ("cyan from a stain on a symbol in the symbol", 0.5, true, true),
            ("white", 0.0, false, true),
            ("discarded white", 0.0, true, false),
        ] {
            let mut d = Document::new(100.0, 100.0);
            let mut file = Document::new(10.0, 10.0);
            d.setup.discard_white_overprint = discards;
            file.setup.discard_white_overprint = !discards;
            let mut art = square(&mut file, BlendMode::Normal);
            let paint = Paint::solid(Color::cmyk(cyan, 0.0, 0.0, 0.0));
            let from_override = what == "cyan from an override";
            let fill = art.appearance.fill_mut().unwrap();
            (fill.paint, fill.overprint) = (if from_override { Paint::None } else { paint.clone() }, true);
            if from_override || what == "cyan in a symbol" {
                symbol(&mut file, "Mark", vec![art]);
                art = instance(&mut file, "Mark");
            }
            if from_override {
                art.extras_mut().symbol_overrides = vec![SymbolOverride { path: vec![0], fill: Some(paint), ..Default::default() }];
            } else if what.contains("stain") {
                let white = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.0));
                art.appearance.fill_mut().unwrap().paint = white;
                symbol(&mut file, "Mark", vec![art]);
                art = instance(&mut file, "Mark");
                if what.contains("in the symbol") {
                    symbol(&mut file, "Holder", vec![art]);
                    art = instance(&mut file, "Holder");
                    art.extras_mut().symbol_overrides = vec![SymbolOverride { path: vec![0], fill: Some(paint), ..Default::default() }];
                } else {
                    art.appearance.set_fill(paint);
                }
            }
            let (p, n) = placed(&mut d, &format!("blending-overprint {what}"));
            read_as(&mut d, &p, file, art);
            let found = [false, true, false].map(|on| n.blends_through_in(&d.symbol_boxes().with_darkened_files(on)));
            assert_eq!(found, [false, blends, false], "{what}");

            // Boxes that have kept an answer about a symbol that holds the file find it again when
            // they start or stop counting the overprints.
            symbol(&mut d, "Card", vec![n]);
            let card = instance(&mut d, "Card");
            let mut boxes = d.symbol_boxes();
            for (on, blends) in [(false, false), (true, blends), (false, false)] {
                boxes = boxes.with_darkened_files(on);
                assert_eq!(card.blends_through_in(&boxes), blends, "{what}, in a symbol, with the same boxes and {on}");
            }
        }
    }

    /// Overprinting characters with a paint count in boxes that draw them with Darken: in a group, in a
    /// symbol and in a placed file. Those of type with a blend mode of its own do not count for the type
    /// itself.
    #[test]
    fn overprinting_characters_count_in_boxes_that_darken_them() {
        use crate::{BrushPlate, CharStyle};
        type Boxes = for<'a> fn(SymbolBoxes<'a>) -> SymbolBoxes<'a>;
        let kinds: [(&str, Boxes, bool); 4] = [
            ("plain", |b| b, false),
            ("darkened files", |b| b.with_darkened_files(true), true),
            ("darkened characters", |b| b.with_darkened_characters(true), true),
            ("a brush plate", |b| b.with_brush_plate(true), true),
        ];
        let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
        for (what, style, overprints) in [
            ("a fill", CharStyle { fill: cyan.clone(), overprint_fill: true, ..Default::default() }, true),
            ("a stroke", CharStyle { stroke: cyan.clone(), stroke_width: 1.0, overprint_stroke: true, ..Default::default() }, true),
            ("no paint", CharStyle { fill: Paint::None, overprint_fill: true, overprint_stroke: true, ..Default::default() }, false),
            ("a fill that knocks out", CharStyle { fill: cyan.clone(), ..Default::default() }, false),
        ] {
            let mut d = Document::new(100.0, 100.0);
            let mut file = Document::new(10.0, 10.0);
            let text =
                |d: &mut Document| Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Default::default(), "A", style.clone()))));
            let (own, inside) = (text(&mut d), text(&mut file));
            let (p, card) = placed(&mut d, &format!("blending-characters {what}"));
            read_as(&mut d, &p, file, inside);
            symbol(&mut d, "Type", vec![own.clone()]);
            let mark = instance(&mut d, "Type");
            let around = group(&mut d, vec![own.clone()]);
            let mut multiplied = own.clone();
            multiplied.blend = BlendMode::Multiply;
            for (how, boxes, darkens) in kinds {
                let boxes = boxes(d.symbol_boxes());
                let blends = overprints && darkens;
                assert_eq!([&own, &around, &mark, &card].map(|n| n.blends_through_in(&boxes)), [blends; 4], "{what}, {how}");
                assert!(!multiplied.blends_through_in(&boxes), "{what}, {how}, in Multiply");
            }
            assert_eq!(own.shows_named_art(), overprints, "{what}");
        }
        // Paint that an instance gives to characters without one.
        let mut d = Document::new(100.0, 100.0);
        for (name, overprint_stroke) in [("Overprints", true), ("Knocks out", false)] {
            let style = CharStyle { fill: Paint::None, overprint_stroke, ..Default::default() };
            let type_object = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Default::default(), "A", style))));
            symbol(&mut d, name, vec![type_object]);
            let mut painted = instance(&mut d, name);
            let boxes = d.symbol_boxes().with_darkened_files(true);
            assert!(!painted.blends_through_in(&boxes), "{name}: nothing is painted");
            painted.extras_mut().symbol_overrides = vec![SymbolOverride { path: vec![0], stroke: Some(cyan.clone()), ..Default::default() }];
            assert_eq!(painted.blends_through_in(&boxes), overprint_stroke, "{name}: a stroke");
            assert!(!painted.blends_through_in(&d.symbol_boxes()), "{name}: a stroke, without the previews");
        }
        // PostScript pages keep the overprint of the characters, whatever the plate converts.
        let mut d = Document::new(100.0, 100.0);
        d.brush_plate = Some(BrushPlate::postscript(|_| {}, DiscardWhite::new(false), Default::default()));
        let style = CharStyle { fill: cyan, overprint_fill: true, ..Default::default() };
        let type_object = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Default::default(), "A", style))));
        assert!(!type_object.blends_through_in(&d.symbol_boxes()));
    }

    /// A white overprint in a file that is placed in another file follows Discard White Overprint of
    /// the outermost document, also right after another one answered for the same files.
    #[test]
    fn a_nested_files_white_overprint_follows_the_outermost_document() {
        let mut inner = Document::new(10.0, 10.0);
        let mut art = square(&mut inner, BlendMode::Normal);
        let fill = art.appearance.fill_mut().unwrap();
        (fill.paint, fill.overprint) = (Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.0)), true);
        let mut outer = Document::new(10.0, 10.0);
        let (p, nested) = placed(&mut outer, "blending-overprint inner");
        read_as(&mut outer, &p, inner, art);
        let mut d = Document::new(100.0, 100.0);
        let (p, card) = placed(&mut d, "blending-overprint outer");
        read_as(&mut d, &p, outer, nested);
        for discards in [true, false, true] {
            d.setup.discard_white_overprint = discards;
            assert_eq!(card.blends_through_in(&d.symbol_boxes().with_darkened_files(true)), !discards, "discards: {discards}");
        }
    }

    /// The marks of a brush decide what an overprinting white stroke knocks out, so such a stroke in a
    /// placed file blends with Discard White Overprint on. One without a brush knocks out.
    #[test]
    fn a_files_white_overprinting_stroke_blends_through_with_a_brush() {
        for with_brush in [true, false] {
            let mut file = Document::new(10.0, 10.0);
            let stamp = square(&mut file, BlendMode::Normal);
            brush(&mut file, "Brush", "art", &stamp);
            let mut line = brushed(&mut file, "Brush");
            let stroke = line.appearance.stroke_mut().unwrap();
            (stroke.paint, stroke.overprint) = (Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.0)), true);
            if !with_brush {
                stroke.brush = None;
            }
            let mut d = Document::new(100.0, 100.0);
            d.setup.discard_white_overprint = true;
            let (p, card) = placed(&mut d, &format!("blending-white-brush {with_brush}"));
            read_as(&mut d, &p, file, line);
            assert_eq!(card.blends_through_in(&d.symbol_boxes().with_darkened_files(true)), with_brush, "with a brush: {with_brush}");
        }
    }

    /// The art of a file that a document prepared for output has mounted is searched by the names it
    /// has there, and its brushed strokes draw with the file's brushes.
    #[test]
    fn a_mounted_file_is_searched_by_the_names_of_the_document_that_holds_it() {
        let mount = |key: &str, file: Document, art: Node| {
            let mut d = Document::new(100.0, 100.0);
            let (p, n) = placed(&mut d, key);
            let blob = crate::ImageBlob::new("application/json", key.as_bytes().to_vec());
            prime(&p, blob.bytes.clone(), (file, art, Rect::new(0.0, 0.0, 10.0, 10.0)));
            d.images.insert(p.key.clone(), blob);
            d.insert(Some(d.layers[0].id), 0, n.clone()).unwrap();
            let mounted = d.with_placed_art().into_owned();
            assert!(mounted.mounted_placement(&p).is_some(), "{key}");
            (mounted, n)
        };

        let mut file = Document::new(10.0, 10.0);
        let art = square(&mut file, BlendMode::Multiply);
        symbol(&mut file, "Mark", vec![art]);
        let mark = instance(&mut file, "Mark");
        let (mut mounted, n) = mount("blending-mounted-symbol", file, mark);
        assert!(n.blends_through_in(&mounted.symbol_boxes()), "the symbol of the file");
        let plain = square(&mut mounted, BlendMode::Normal);
        let mark = mounted.symbols.iter_mut().find(|s| s.name.ends_with("/Mark")).unwrap();
        mark.art = Arc::new(plain);
        assert!(!n.blends_through_in(&mounted.symbol_boxes()), "the symbol as it is mounted");

        let mut file = Document::new(10.0, 10.0);
        let art = square(&mut file, BlendMode::Multiply);
        brush(&mut file, "Brush", "art", &art);
        let line = brushed(&mut file, "Brush");
        let (mounted, n) = mount("blending-mounted-brush", file, line);
        assert!(n.blends_through_in(&mounted.symbol_boxes()), "the brush of the file");
    }

    /// An overprinting stroke with a brush blends with the print plate it is drawn on, whatever its
    /// opacity, also in a file placed there. PostScript plates are left out: those pages keep the
    /// overprint of the stroke.
    #[test]
    fn overprinting_brushed_strokes_blend_through_on_a_plate() {
        use crate::BrushPlate;
        for (n, (opacity, overprint)) in [(1.0, true), (0.5, true), (1.0, false), (0.5, false)].into_iter().enumerate() {
            let mut d = Document::new(100.0, 100.0);
            let art = square(&mut d, BlendMode::Normal);
            brush(&mut d, "Brush", "art", &art);
            let mut line = brushed(&mut d, "Brush");
            let stroke = line.appearance.stroke_mut().unwrap();
            (stroke.opacity, stroke.overprint) = (opacity, overprint);
            let (p, card) = placed(&mut d, &format!("blending-plate {n}"));
            let file = d.clone();
            read_as(&mut d, &p, file, line.clone());
            let postscript = BrushPlate::postscript(|_| {}, DiscardWhite::new(false), Default::default());
            for (plate, blends) in [(None, false), (Some(postscript), false), (Some(BrushPlate::new(|_| {}, None)), overprint)] {
                d.brush_plate = plate;
                let boxes = d.symbol_boxes();
                assert_eq!([&line, &card].map(|n| n.blends_through_in(&boxes)), [blends; 2], "opacity {opacity}, overprint {overprint}");
            }
        }
    }
}
