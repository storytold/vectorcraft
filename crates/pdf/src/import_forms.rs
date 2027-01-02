//! The forms a file draws with font features include old style figures, small capitals, fractions,
//! ordinals, ligatures, contextual alternates, and the brackets, commas, and long vowel marks of
//! vertical type. A PDF file names the characters of a glyph and not
//! the OpenType feature it was set with, and a font embedded in part numbers its glyphs anew, so a
//! form is told by its outline: [`FormSearch`] looks for it among the glyphs that the features of
//! the installed face give for the characters, and [`set_forms`] sets a line in the features, or
//! with the glyphs, that draw it so.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::Arc;

use kurbo::{Affine, BezPath, Point, Vec2};
use vectorcraft_doc::{CharStyle, TextKind, TextObject, TextRun};
use vectorcraft_text::{FeatureGlyph, FontDb, FontFace, OtFeatures, PositionedGlyph, TextLayout};

use crate::import::same_shape;
use crate::import_text::Upright;

/// How far a point of a glyph's outline may be from the same point of the installed font's
/// (thousandths of an em).
const REACH: f64 = 2.0;

/// The most characters of one glyph whose ligature is looked for.
const MAX_JOINED: usize = 8;

/// The most sets of features tried on a line.
const MAX_SETS: usize = 24;

/// The most steps that giving each form of a line a glyph of its own takes ([`each_has_one`]). A line that needs
/// more counts as one without some of its forms.
const MAX_STEPS: usize = 1 << 22;

/// How many times one import looks for a glyph of its file among those the features of an installed
/// face give.
const MAX_FORM_SEARCHES: usize = 2048;

/// [`MAX_FORM_SEARCHES`], lowered by tests that need an import past it.
#[cfg(not(test))]
fn max_form_searches() -> usize {
    MAX_FORM_SEARCHES
}

#[cfg(test)]
thread_local! {
    pub(crate) static TEST_MAX_FORM_SEARCHES: Cell<usize> = const { Cell::new(MAX_FORM_SEARCHES) };
}

#[cfg(test)]
fn max_form_searches() -> usize {
    TEST_MAX_FORM_SEARCHES.with(Cell::get)
}

/// The import could have missed a form or found one that live type cannot draw.
pub(crate) const LOST_FORMS_NOTE: &str = "some characters may have come in without the form that the file draws them in (such as small capitals)";

/// The feature that gives a character its form for vertical type, which vertical layout has on.
const VERTICAL: [u8; 4] = *b"vert";

/// The features that come before the others when several give the same glyph.
const LIKELY: [&str; 13] = ["smcp", "onum", "lnum", "pnum", "tnum", "frac", "ordn", "sups", "subs", "swsh", "dlig", "titl", "salt"];

/// A form of a character, or a ligature of several, that an installed face gives with its OpenType
/// features.
#[derive(Debug)]
pub(crate) struct DrawnForm {
    /// The font and the glyph of the file that draw it.
    drawn_by: (u128, u32),
    /// The outline of that glyph (thousandths of an em, y up).
    outline: BezPath,
    face: Arc<FontFace>,
    /// The characters it stands for.
    text: String,
    /// The glyphs of the face with its outline, most often one.
    gids: Vec<u32>,
    /// The feature sets to try in a character style, with shorter sets first. For a ligature, each
    /// set is also tried with standard ligatures disabled. The list is empty for a form that only
    /// features outside the character style give (such as `case` or `c2sc`).
    sets: Vec<Vec<String>>,
    /// The sets of one of those features with another one, in the same order. They are tried where none of
    /// [`sets`](Self::sets) draws the form: the rules of that feature can ask for other characters beside it.
    more_sets: Vec<Vec<String>>,
    /// Default features can draw this form, and no feature of a character style supplies it.
    /// The line's layout determines whether those features draw it in context.
    by_default: bool,
    /// Its cell in a column, for a form that vertical layout gives the character.
    column: Option<ColumnCell>,
}

/// Where vertical layout sets an upright glyph in a column (thousandths of an em).
#[derive(Clone, Copy, Debug, PartialEq)]
struct ColumnCell {
    /// The top center of its cell from the glyph's origin, y up.
    top: Point,
    /// How far down the cell reaches, where the next one starts.
    advance: f64,
}

impl ColumnCell {
    /// The cell of `text` drawn with one of glyphs `gids` of `face`. `None` when vertical layout draws it
    /// with another glyph, or lays the glyph on its side.
    fn of(face: &FontFace, text: &str, gids: &[u32]) -> Option<Self> {
        let style = CharStyle {
            font_family: face.family.clone(),
            font_style: face.style.clone(),
            font_version: Some(face.version.clone()),
            size: 1000.0,
            ..CharStyle::default()
        };
        let column = TextObject { vertical: true, ..TextObject::point(Point::ORIGIN, text, style) };
        let layout = vectorcraft_text::layout(FontDb::global(), &column);
        let [glyph] = layout.glyphs.as_slice() else { return None };
        let origin = glyph.xf * Point::ORIGIN;
        // The column starts at the origin of the type's space, where y is down.
        let cell = Self { top: Point::new(-origin.x, origin.y), advance: glyph.advance };
        (glyph.upright && glyph.font_id == face.id() && gids.contains(&glyph.gid)).then_some(cell)
    }
}

/// The outline of glyph `gid` of `face` in the space of a file's glyphs: thousandths of an em, y up.
fn in_file_space(face: &FontFace, gid: u32) -> BezPath {
    let k = 1000.0 / face.units_per_em();
    // Installed outlines are y-down in font units.
    Affine::new([k, 0.0, 0.0, -k, 0.0, 0.0]) * FontDb::global().outline(face, gid).as_ref().clone()
}

/// `features` as the tags of a character style, in the order it writes them. `None` when a style
/// can't hold one of them, and for `aalt`, which has every alternate of a character.
fn style_tags(features: &[([u8; 4], u16)]) -> Option<Vec<String>> {
    let tag = |(tag, value): &([u8; 4], u16)| {
        let name = std::str::from_utf8(tag).ok().filter(|name| *name != "aalt")?;
        let tag = if *value == 1 { name.to_string() } else { format!("{name}={value}") };
        OtFeatures::known_tag(&tag).then_some(tag)
    };
    let tags = features.iter().map(tag).collect::<Option<Vec<_>>>()?;
    Some(OtFeatures::from_tags(tags.iter().map(String::as_str)).to_tags())
}

/// Shorter feature sets for the same glyph rank first, with ties ordered by [`LIKELY`].
fn rank(tags: &[String]) -> (usize, Vec<usize>) {
    let place = |tag: &String| LIKELY.iter().position(|likely| OtFeatures::tag_name(tag) == *likely).unwrap_or(LIKELY.len());
    (tags.len(), tags.iter().map(place).collect())
}

impl DrawnForm {
    /// Can a glyph that stands for `text` be a form of it: one character, or as many as a ligature has,
    /// none of a script whose letters join? The forms of those follow from the letters next to them.
    pub fn may_be_of(text: &str) -> bool {
        (1..=MAX_JOINED).contains(&text.chars().take(MAX_JOINED + 1).count()) && !text.chars().any(vectorcraft_text::joins_letters)
    }

    /// Does `face` draw `text`, one character, with `outline` (in the space of a file's glyphs) by
    /// default?
    pub fn is_usual(face: &FontFace, text: &str, outline: &BezPath) -> bool {
        let mut chars = text.chars();
        let (Some(c), None) = (chars.next(), chars.next()) else { return false };
        same_shape(outline, &in_file_space(face, face.glyph_for(c)), REACH)
    }

    /// Finds a form of `text` when a feature of `face` gives a glyph with the same `outline` as the glyph
    /// `drawn_by` of the file, measured in thousandths of an em with y up. It returns `None` for the usual
    /// glyph, for a missing match, for text that has no form of its own ([`may_be_of`](Self::may_be_of)),
    /// or when `search` has no searches left. A ligature that no style feature gives has an empty list of
    /// feature sets. A ligature has candidate feature sets with and without `-liga`, because a standard
    /// ligature can replace some of its characters before the feature that gives it can act.
    fn of(drawn_by: (u128, u32), face: &Arc<FontFace>, text: &str, outline: &BezPath, search: &FormSearch) -> Option<Self> {
        if outline.elements().is_empty() || !Self::may_be_of(text) || Self::is_usual(face, text, outline) {
            return None;
        }
        let glyphs: Vec<u32> = text.chars().map(|c| face.glyph_for(c)).collect();
        if glyphs.contains(&0) || !search.take() {
            return None;
        }
        let mut compared: HashMap<u32, bool> = HashMap::new();
        let mut draws = |gid: u32| *compared.entry(gid).or_insert_with(|| same_shape(outline, &in_file_space(face, gid), REACH));
        let given = face.feature_glyphs(&glyphs);
        let found: Vec<FeatureGlyph> = given.glyphs.into_iter().filter(|g| draws(g.gid)).collect();
        if found.is_empty() {
            if given.cut_short {
                search.cut_short.set(true);
            }
            return None;
        }
        let mut gids: Vec<u32> = found.iter().map(|g| g.gid).collect();
        gids.sort_unstable();
        gids.dedup();
        let mut seen = HashSet::new();
        let tags = found.iter().filter_map(|g| style_tags(&g.features));
        let sets: Vec<Vec<String>> = tags.filter(|tags| !tags.is_empty() && seen.insert(tags.clone())).collect();
        // A feature that gives the form alone most often needs no other with it.
        let alone: HashSet<String> = sets.iter().filter(|tags| tags.len() == 1).flatten().cloned().collect();
        let (sets, more_sets): (Vec<_>, Vec<_>) = sets.into_iter().partition(|tags| tags.len() == 1 || !tags.iter().any(|tag| alone.contains(tag)));
        let to_try = |mut sets: Vec<Vec<String>>| {
            if glyphs.len() > 1 {
                let without_liga: Vec<_> =
                    sets.iter().map(|tags| OtFeatures::from_tags(tags.iter().map(String::as_str).chain(["-liga"])).to_tags()).collect();
                sets.extend(without_liga);
            }
            sets.sort_by_cached_key(|tags| rank(tags));
            sets
        };
        let (sets, more_sets) = (to_try(sets), to_try(more_sets));
        let by_default = sets.is_empty() && found.iter().any(|g| g.features.is_empty());
        let in_columns = found.iter().any(|g| g.features.iter().any(|(tag, _)| *tag == VERTICAL));
        let column = in_columns.then(|| ColumnCell::of(face, text, &gids)).flatten();
        let (outline, face, text) = (outline.clone(), face.clone(), text.to_string());
        Some(Self { drawn_by, outline, face, text, gids, sets, more_sets, by_default, column })
    }

    /// The font of the file whose glyph draws it.
    pub fn font(&self) -> u128 {
        self.drawn_by.0
    }

    /// How many characters it stands for.
    pub fn characters(&self) -> usize {
        self.text.chars().count()
    }

    /// Is it the form vertical type has for its character?
    pub fn is_vertical(&self) -> bool {
        self.column.is_some()
    }

    /// Its place in a column when drawn by matrix `m` at `size` points, and its `advance` on a
    /// horizontal baseline.
    pub fn upright(&self, m: Affine, size: f64, advance: f64) -> Option<Upright> {
        self.column.map(|cell| Upright { top: m * cell.top, advance: Some(Vec2::new(advance, cell.advance * size / 1000.0)) })
    }

    /// Is `glyph` of a layout this form? A line can be set in another face than the one that the form was found
    /// in, such as another version of it. Then the glyph with the same outline is the form.
    fn is(&self, glyph: &PositionedGlyph) -> bool {
        if glyph.font_id == self.face.id() {
            return self.gids.contains(&glyph.gid);
        }
        FontDb::global().face_by_id(glyph.font_id).is_some_and(|face| same_shape(&self.outline, &in_file_space(&face, glyph.gid), REACH))
    }

    /// Does it draw `typed`, characters of a line? A bracket that is set right to left is drawn as the
    /// one that mirrors it.
    fn draws(&self, typed: impl Iterator<Item = char>) -> bool {
        let one = self.characters() == 1;
        let same = |(typed, drawn): (char, char)| typed == drawn || (one && vectorcraft_text::mirrored_char(typed) == Some(drawn));
        let typed: Vec<char> = typed.collect();
        typed.len() == self.characters() && typed.into_iter().zip(self.text.chars()).all(same)
    }
}

/// The font and the glyph of a file, the installed face and the characters that a form is looked for with.
type Looked = (u128, u32, u32, String);

/// The font and the glyph of a file, and the characters that it draws.
type PlacedGlyph = (u128, u32, String);

/// The forms that the glyphs of a file draw their characters in, each looked for once.
pub(crate) struct FormSearch {
    found: RefCell<HashMap<Looked, Option<Arc<DrawnForm>>>>,
    /// The outline of each glyph, and the cell in a column that it was last placed by.
    placed: RefCell<HashMap<PlacedGlyph, (BezPath, Option<ColumnCell>)>>,
    /// How many more times a glyph is looked for among those the features of a face give.
    left: Cell<usize>,
    /// Whether one was not looked for because there was no search left, or was not found where the search
    /// in the font came to a limit.
    cut_short: Cell<bool>,
}

impl FormSearch {
    pub fn new() -> Self {
        Self { found: RefCell::default(), placed: RefCell::default(), left: Cell::new(max_form_searches()), cut_short: Cell::new(false) }
    }

    /// The form that glyph `glyph` of font `font` draws `text` in, when a feature of `face` gives it
    /// ([`DrawnForm::of`]). `outline` gives the glyph's outline.
    pub fn find(&self, (font, glyph): (u128, u32), face: &Arc<FontFace>, text: &str, outline: impl FnOnce() -> BezPath) -> Option<Arc<DrawnForm>> {
        if !DrawnForm::may_be_of(text) {
            return None;
        }
        let looked = (font, glyph, face.id(), text.to_string());
        if let Some(form) = self.found.borrow().get(&looked) {
            return form.clone();
        }
        let form = DrawnForm::of((font, glyph), face, text, &outline(), self).map(Arc::new);
        self.found.borrow_mut().insert(looked, form.clone());
        form
    }

    /// Makes `form` the one that `face` gives for the same glyph of the file. It stays as it is when that face
    /// has none.
    pub fn take_face(&self, form: &mut Arc<DrawnForm>, face: &Arc<FontFace>) {
        if let Some(found) = self.find(form.drawn_by, face, &form.text, || form.outline.clone()) {
            *form = found;
        }
    }

    /// Notes that glyph `glyph` of font `font`, which draws `text`, was placed by the cell that `form` has in a
    /// column, or on a horizontal line when it has none. `outline` gives the glyph's outline.
    pub fn note_placed(&self, (font, glyph): (u128, u32), text: &str, form: Option<&Arc<DrawnForm>>, outline: impl FnOnce() -> BezPath) {
        if DrawnForm::may_be_of(text) {
            let mut placed = self.placed.borrow_mut();
            let (_, cell) = placed.entry((font, glyph, text.to_string())).or_insert_with(|| (outline(), None));
            *cell = form.and_then(|form| form.column);
        }
    }

    /// Was a glyph of font `font` [placed](Self::note_placed) by another cell than the one `face` gives it, or
    /// does only one of the two exist?
    pub fn is_moved_by(&self, font: u128, face: &Arc<FontFace>) -> bool {
        self.placed.borrow().iter().filter(|((of, ..), _)| *of == font).any(|((_, glyph, text), (outline, cell))| {
            let form = self.find((font, *glyph), face, text, || outline.clone());
            form.and_then(|form| form.column) != *cell
        })
    }

    /// Could a form have been missed because of a limit on the searches or on one of them?
    pub fn is_cut_short(&self) -> bool {
        self.cut_short.get()
    }

    /// Takes one of the searches left. `false` when there is none.
    fn take(&self) -> bool {
        let left = self.left.get().checked_sub(1);
        match left {
            Some(left) => self.left.set(left),
            None => self.cut_short.set(true),
        }
        left.is_some()
    }
}

/// What the file draws for a character of a line.
#[derive(Clone, Copy)]
enum Wanted<'a> {
    /// What the line draws for it without features.
    Usual,
    Form(&'a DrawnForm),
    /// No glyph of its own: it is in the ligature that starts before it.
    Joined,
}

/// What a character of a line is set with.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Setting {
    Plain,
    /// A set of features, by its index.
    Features(usize),
    /// The glyph of its form ([`CharStyle::glyph_alternate`]).
    Glyph,
}

/// The glyphs of the cluster that starts at each character of a line, by their index in its `layout`, where the
/// characters start at the bytes `starts` of its text.
fn clusters(layout: &TextLayout, starts: impl Iterator<Item = usize>) -> Vec<Vec<usize>> {
    let mut at: HashMap<usize, Vec<usize>> = HashMap::new();
    for (i, g) in layout.glyphs.iter().enumerate().filter(|(_, g)| g.len > 0) {
        at.entry(g.byte).or_default().push(i);
    }
    starts.map(|byte| at.remove(&byte).unwrap_or_default()).collect()
}

/// What a layout draws for the characters of a line.
struct Drawn {
    layout: TextLayout,
    /// The glyphs of the cluster that starts at each character, by their index: none for the later
    /// characters of a ligature.
    clusters: Vec<Vec<usize>>,
}

impl Drawn {
    /// What is drawn for the characters of `t`, a line, set straight.
    fn of(t: &TextObject) -> Self {
        let level = TextObject { kind: TextKind::Point, xf: Affine::IDENTITY, ..t.clone() };
        let layout = vectorcraft_text::layout(FontDb::global(), &level);
        let clusters = clusters(&layout, level.plain_text().char_indices().map(|(byte, _)| byte));
        Self { layout, clusters }
    }

    /// The glyphs of the cluster that starts at a character.
    fn glyphs(&self, character: usize) -> impl Iterator<Item = &PositionedGlyph> {
        self.clusters.get(character).into_iter().flatten().filter_map(|i| self.layout.glyphs.get(*i))
    }
}

/// A set of features tried on a line.
struct Tried<'a> {
    features: &'a [String],
    /// Where the characters from each one on stop being drawn as the file draws them, with these features on
    /// for the whole line.
    ends: Vec<usize>,
}

/// A line of type and what the file draws for its characters.
struct Line<'a> {
    type_object: &'a TextObject,
    chars: Vec<char>,
    wanted: Vec<Wanted<'a>>,
    /// At least one form has different characters from the text at its position.
    mismatched: bool,
    /// What the line draws without features.
    usual: Drawn,
    /// The sets of features tried on it ([`try_sets`](Self::try_sets)).
    sets: Vec<Tried<'a>>,
}

impl<'a> Line<'a> {
    fn of(t: &'a TextObject, forms: &'a BTreeMap<usize, Arc<DrawnForm>>, skip_default: bool) -> Self {
        let chars: Vec<char> = t.runs.iter().flat_map(|run| run.text.chars()).collect();
        let mut wanted = vec![Wanted::Usual; chars.len()];
        let mut mismatched = false;
        for (&start, form) in forms.iter().filter(|(_, form)| !skip_default || !form.by_default) {
            let count = form.characters();
            if !form.draws(chars.iter().skip(start).take(count).copied()) {
                mismatched = true;
                continue;
            }
            for (i, wanted) in wanted.iter_mut().enumerate().skip(start).take(count) {
                *wanted = if i == start { Wanted::Form(form) } else { Wanted::Joined };
            }
        }
        Self { type_object: t, chars, wanted, mismatched, usual: Drawn::of(t), sets: vec![] }
    }

    /// Tries sets of features on the line, of which each item of `given` has the ones of a form: the likeliest
    /// of each form first, and at most [`MAX_SETS`] on a line.
    fn try_sets(&mut self, given: &[&'a [Vec<String>]]) {
        let most = given.iter().map(|sets| sets.len()).max().unwrap_or(0);
        let nth = (0..most).flat_map(|n| given.iter().filter_map(move |sets| sets.get(n)));
        let mut seen: HashSet<&[String]> = self.sets.iter().map(|set| set.features).collect();
        let room = MAX_SETS.saturating_sub(self.sets.len());
        // test-lint: allow silent-cut a form whose features are left out gets its glyph, or the import warns that it is lost
        let new: Vec<&'a [String]> = nth.map(Vec::as_slice).filter(|set| seen.insert(*set)).take(room).collect();
        for features in new {
            let ends = self.stretches(features);
            self.sets.push(Tried { features, ends });
        }
    }

    /// Is character `i` drawn in `drawn` as the file draws it?
    fn alike(&self, i: usize, drawn: &Drawn) -> bool {
        match self.wanted.get(i).copied().unwrap_or(Wanted::Usual) {
            Wanted::Form(form) => drawn.glyphs(i).map(|g| form.is(g)).eq([true]),
            Wanted::Joined => drawn.glyphs(i).next().is_none(),
            Wanted::Usual => {
                let same = |(a, b): (&PositionedGlyph, &PositionedGlyph)| (a.font_id, a.gid) == (b.font_id, b.gid) || self.same_outline(a, b);
                drawn.glyphs(i).count() == self.usual.glyphs(i).count() && drawn.glyphs(i).zip(self.usual.glyphs(i)).all(same)
            }
        }
    }

    /// Do glyphs `a` and `b` of two layouts of the line draw the same? A feature can give a full stop
    /// of its own that looks like the usual one.
    fn same_outline(&self, a: &PositionedGlyph, b: &PositionedGlyph) -> bool {
        let at_origin = |g: &PositionedGlyph| Affine::translate(-g.origin.to_vec2()) * g.outline.clone();
        let size = self.type_object.runs.get(b.run).map_or(1.0, |run| run.style.size);
        same_shape(&at_origin(a), &at_origin(b), size * REACH / 1000.0)
    }

    /// The characters that `drawn` doesn't draw as the file does.
    fn unlike(&self, drawn: &Drawn) -> Vec<usize> {
        (0..self.chars.len()).filter(|&i| !self.alike(i, drawn)).collect()
    }

    /// For each character, where the characters from it on stop being drawn as the file draws them
    /// with features `set` on for the whole line.
    fn stretches(&self, set: &[String]) -> Vec<usize> {
        let mut t = self.type_object.clone();
        for run in &mut t.runs {
            run.style.features = set.to_vec();
        }
        let drawn = Drawn::of(&t);
        let mut end = self.chars.len();
        let mut ends: Vec<usize> = (0..self.chars.len())
            .rev()
            .map(|i| {
                if !self.alike(i, &drawn) {
                    end = i;
                }
                end
            })
            .collect();
        ends.reverse();
        ends
    }

    /// What each character is set with so that the line draws the forms: from each character that is
    /// drawn `unlike` the file without features, the features that reach furthest, and the glyph
    /// itself where none draw it and the form has only one character.
    fn settings(&self, unlike: &[usize]) -> Vec<Setting> {
        let mut settings = vec![Setting::Plain; self.chars.len()];
        let mut done = 0;
        for &start in unlike {
            if start < done {
                continue;
            }
            // The end of the last character before `end` that is unlike.
            let last_before = |end: usize| unlike.partition_point(|i| *i < end).checked_sub(1).and_then(|i| unlike.get(i)).map_or(0, |i| i + 1);
            let mut best: Option<(usize, &[usize], usize)> = None;
            for (set, Tried { ends, .. }) in self.sets.iter().enumerate() {
                let to = ends.get(start).map_or(0, |end| last_before(*end));
                if to > start && best.is_none_or(|(_, _, most)| to > most) {
                    best = Some((set, ends.as_slice(), to));
                }
            }
            let (setting, range) = match best {
                Some((set, ends, to)) => (Setting::Features(set), self.whole_words(ends, done, start, to)),
                None => (self.fallback(start), start..start + 1),
            };
            done = range.end;
            for s in settings.iter_mut().take(range.end).skip(range.start) {
                *s = setting;
            }
        }
        settings
    }

    /// A glyph choice can draw a form for a single character.
    fn fallback(&self, i: usize) -> Setting {
        match self.wanted.get(i) {
            Some(Wanted::Form(form)) if form.characters() == 1 => Setting::Glyph,
            _ => Setting::Plain,
        }
    }

    /// Characters `start` to `to` with the rest of the words they are in, as far as the features
    /// with these `ends` draw it as the file does, from character `from` on.
    fn whole_words(&self, ends: &[usize], from: usize, start: usize, to: usize) -> std::ops::Range<usize> {
        let joins = |i: &usize| self.chars.get(*i).is_some_and(|c| !c.is_whitespace()) && ends.get(*i).is_some_and(|end| end > i);
        let first = (from..start).rev().take_while(joins).last().unwrap_or(start);
        let end = (to..self.chars.len()).take_while(joins).last().map_or(to, |last| last + 1);
        first..end
    }

    /// The runs of the line with each character set as `settings` say.
    fn runs(&self, settings: &[Setting]) -> Vec<TextRun> {
        let mut out: Vec<TextRun> = Vec::with_capacity(self.type_object.runs.len());
        let mut i = 0;
        for run in &self.type_object.runs {
            let mut before = None;
            for c in run.text.chars() {
                let setting = settings.get(i).copied().unwrap_or(Setting::Plain);
                match out.last_mut() {
                    Some(open) if before == Some(setting) && setting != Setting::Glyph => open.text.push(c),
                    _ => out.push(TextRun::new(c, self.style(&run.style, setting, i, c))),
                }
                before = Some(setting);
                i += 1;
            }
        }
        out
    }

    /// `style` for character `c` at index `i`, set as `setting` says.
    fn style(&self, style: &CharStyle, setting: Setting, i: usize, c: char) -> CharStyle {
        let mut style = style.clone();
        match (setting, self.wanted.get(i)) {
            (Setting::Features(set), _) => style.features = self.sets.get(set).map_or_else(Vec::new, |set| set.features.to_vec()),
            // A glyph is chosen for one character, not for a ligature.
            (Setting::Glyph, Some(Wanted::Form(form))) if form.characters() == 1 => {
                style.glyph_alternate = form.gids.first().map(|gid| form.face.choice(c, *gid));
            }
            _ => {}
        }
        style
    }
}

/// Sets the characters of line `t` so that it draws the `forms` the file draws, each by the index of
/// its first character. Stretches of the line get the features that draw most of it as the file
/// does, in whole words where they leave the rest of a word as it is, and a character whose form no
/// feature of a style gives gets the glyph itself. The line stays as it is when that brings it no
/// closer to the file. It returns whether all forms match the text and are drawn in the retained runs.
/// This includes forms supplied by default features. In a line with a character that may be drawn out of
/// reading order, those are left to [`draws_forms`] ([`unchecked_forms`]).
pub(crate) fn set_forms(t: &mut TextObject, forms: &BTreeMap<usize, Arc<DrawnForm>>) -> bool {
    if forms.is_empty() {
        return true;
    }
    let skip_default = forms.values().any(|form| form.by_default) && may_reorder(t);
    if skip_default && forms.values().all(|form| form.by_default) {
        return true;
    }
    if t.runs.iter().any(|run| run.inline.is_some()) {
        return false;
    }
    let mut line = Line::of(t, forms, skip_default);
    let matched = !line.mismatched;
    let unlike = line.unlike(&line.usual);
    if unlike.is_empty() {
        return matched;
    }
    line.try_sets(&forms.values().map(|form| form.sets.as_slice()).collect::<Vec<_>>());
    let mut settings = line.settings(&unlike);
    // The other sets of the forms that none of those draws.
    let drawn = |i: &usize| matches!(settings.get(*i), Some(Setting::Features(_)));
    let others: Vec<&[Vec<String>]> =
        unlike.iter().filter(|i| !drawn(i)).filter_map(|i| forms.get(i)).map(|form| form.more_sets.as_slice()).collect();
    if others.iter().any(|sets| !sets.is_empty()) {
        line.try_sets(&others);
        settings = line.settings(&unlike);
    }
    let mut best = (unlike.len(), None);
    // A form can depend on characters beyond its stretch. A second try uses glyph choices for
    // the forms of single characters that are still missing.
    for _ in 0..2 {
        if settings.iter().all(|setting| *setting == Setting::Plain) {
            break;
        }
        let set = TextObject { runs: line.runs(&settings), ..t.clone() };
        let left = line.unlike(&Drawn::of(&set));
        for i in &left {
            if let Some(setting) = settings.get_mut(*i) {
                *setting = line.fallback(*i);
            }
        }
        if left.len() < best.0 {
            best = (left.len(), Some(set.runs));
        }
        if left.is_empty() {
            break;
        }
    }
    if let Some(runs) = best.1 {
        t.runs = runs;
    }
    matched && best.0 == 0
}

/// Does line `t` have a character that the file may draw out of reading order?
fn may_reorder(t: &TextObject) -> bool {
    t.runs.iter().any(|run| crate::import_syllables::may_move(&run.text))
}

/// Those of the `forms` of line `t` that [`set_forms`] does not check: the forms that default features
/// supply, in a line with a character that may be drawn out of reading order. The features give them only
/// once the line is in reading order.
pub(crate) fn unchecked_forms(t: &TextObject, forms: &BTreeMap<usize, Arc<DrawnForm>>) -> Vec<Arc<DrawnForm>> {
    if may_reorder(t) { forms.values().filter(|form| form.by_default).cloned().collect() } else { vec![] }
}

/// The characters of those of `forms`, the forms of a line by the index of their first character, that its `layout`
/// draws in their place. The characters of the line start at the bytes `starts` of its text.
pub(crate) fn forms_in_place(
    layout: &TextLayout,
    starts: impl Iterator<Item = usize>,
    forms: &BTreeMap<usize, Arc<DrawnForm>>,
) -> Vec<std::ops::Range<usize>> {
    if forms.is_empty() {
        return vec![];
    }
    let clusters = clusters(layout, starts);
    let drawn = |(&start, form): (&usize, &Arc<DrawnForm>)| {
        let glyphs = clusters.get(start)?.iter().filter_map(|i| layout.glyphs.get(*i));
        glyphs.map(|glyph| form.is(glyph)).eq([true]).then(|| start..start + form.characters())
    };
    forms.iter().filter_map(drawn).collect()
}

/// Does line `t` draw all of `forms`, in any place on it? Each of them needs a glyph of its own.
pub(crate) fn draws_forms(t: &TextObject, forms: &[Arc<DrawnForm>]) -> bool {
    if forms.is_empty() {
        return true;
    }
    let mut wanted: BTreeMap<(u32, &[u32]), (&DrawnForm, usize)> = BTreeMap::new();
    for form in forms {
        wanted.entry((form.face.id(), form.gids.as_slice())).or_insert((form.as_ref(), 0)).1 += 1;
    }
    let layout = Drawn::of(t).layout;
    let mut drawn: BTreeMap<(u32, u32), (&PositionedGlyph, usize)> = BTreeMap::new();
    for glyph in &layout.glyphs {
        drawn.entry((glyph.font_id, glyph.gid)).or_insert((glyph, 0)).1 += 1;
    }
    let drawn_by = |form: &DrawnForm| drawn.values().enumerate().filter(|(_, (glyph, _))| form.is(glyph)).map(|(kind, _)| kind).collect();
    let forms: Vec<(usize, Vec<usize>)> = wanted.values().map(|(form, count)| (*count, drawn_by(form))).collect();
    each_has_one(&forms, drawn.values().map(|(_, count)| *count).collect())
}

/// Can each of `forms` have a glyph of its own? The forms are given by kind, each with how many there are of it
/// and the kinds of glyphs that draw it, and `free` tells how many glyphs there are of each kind.
fn each_has_one(forms: &[(usize, Vec<usize>)], mut free: Vec<usize>) -> bool {
    // For each kind of glyph, how many the forms of each kind have.
    let mut held: Vec<BTreeMap<usize, usize>> = vec![BTreeMap::new(); free.len()];
    let mut steps = 0;
    for (first, (count, _)) in forms.iter().enumerate() {
        for _ in 0..*count {
            // The form takes a free glyph, or one whose form can take another one in its place, and so on. This
            // looks for the shortest such chain: which form takes each kind of glyph, and which kind each of the
            // others gives up.
            let mut takers: BTreeMap<usize, usize> = BTreeMap::new();
            let mut gives_up: BTreeMap<usize, usize> = BTreeMap::new();
            let mut open = VecDeque::from([first]);
            let mut last = None;
            'chain: while let Some(form) = open.pop_front() {
                for &glyph in &forms[form].1 {
                    steps += 1 + held[glyph].len();
                    if steps > MAX_STEPS {
                        return false;
                    }
                    if takers.contains_key(&glyph) {
                        continue;
                    }
                    takers.insert(glyph, form);
                    if free[glyph] > 0 {
                        last = Some(glyph);
                        break 'chain;
                    }
                    for &holder in held[glyph].keys() {
                        if holder != first && !gives_up.contains_key(&holder) {
                            gives_up.insert(holder, glyph);
                            open.push_back(holder);
                        }
                    }
                }
            }
            let Some(last) = last else { return false };
            free[last] -= 1;
            let mut taken = Some(last);
            while let Some((glyph, form)) = taken.and_then(|glyph| Some((glyph, *takers.get(&glyph)?))) {
                *held[glyph].entry(form).or_default() += 1;
                taken = gives_up.get(&form).copied();
                if let Some(left) = taken.and_then(|given| held[given].get_mut(&form)) {
                    *left -= 1;
                }
            }
            for &glyph in gives_up.values() {
                held[glyph].retain(|_, count| *count > 0);
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const SANS: &str = "Source Sans 3";
    const SERIF: &str = "Source Serif 4";

    fn line(family: &str, text: &str, features: &[&str]) -> TextObject {
        let features = features.iter().map(|tag| tag.to_string()).collect();
        TextObject::point(Point::ORIGIN, text, CharStyle { font_family: family.into(), size: 20.0, features, ..CharStyle::default() })
    }

    /// The form each glyph of `t` is, as a file that draws `t` has it.
    fn forms(t: &TextObject) -> BTreeMap<usize, Arc<DrawnForm>> {
        let style = t.first_style();
        let face = FontDb::global().face(&style.font_family, &style.font_style).expect("a bundled face");
        let text = t.plain_text();
        let layout = vectorcraft_text::layout(FontDb::global(), t);
        let form = |g: &PositionedGlyph| {
            let form = DrawnForm::of((1, 0), &face, &text[g.byte..g.byte + g.len], &in_file_space(&face, g.gid), &FormSearch::new())?;
            Some((text[..g.byte].chars().count(), Arc::new(form)))
        };
        layout.glyphs.iter().filter_map(form).collect()
    }

    /// The first glyph of each character of `t`.
    fn glyphs(t: &TextObject) -> Vec<Option<u32>> {
        let drawn = Drawn::of(t);
        (0..t.plain_text().chars().count()).map(|i| drawn.glyphs(i).next().map(|g| g.gid)).collect()
    }

    /// The runs of `t`, each with its features.
    fn runs(t: &TextObject) -> Vec<(String, String)> {
        t.runs.iter().map(|run| (run.text.clone(), run.style.features.join(" "))).collect()
    }

    /// `text` with no features, set in the forms it has in `family` with `features` on.
    fn reset(family: &str, text: &str, features: &[&str]) -> TextObject {
        let mut t = line(family, text, &[]);
        set_forms(&mut t, &forms(&line(family, text, features)));
        t
    }

    /// Type that the features draw as they did comes back with them, on the words that need them: old
    /// style figures that are proportional too take both features, small capitals the capital they
    /// start with, and the digits of a fraction and its slash one feature.
    #[test]
    fn the_forms_of_a_line_come_from_its_features() {
        type Row = (&'static str, &'static str, &'static [&'static str], &'static [(&'static str, &'static str)]);
        let rows: [Row; _] = [
            (SERIF, "In 1984 and 1985", &["onum"], &[("In ", ""), ("1984 and 1985", "onum")]),
            (SANS, "No 1984.", &["onum", "pnum"], &[("No ", ""), ("1984.", "onum pnum")]),
            (SANS, "Hello World", &["smcp"], &[("Hello World", "smcp")]),
            (SANS, "1/2 cup", &["frac"], &[("1/2", "frac"), (" cup", "")]),
            (SANS, "2a", &["ordn"], &[("2a", "ordn")]),
            (SANS, "plain 12", &[], &[("plain 12", "")]),
        ];
        for (family, text, features, wanted) in rows {
            let t = reset(family, text, features);
            let runs = runs(&t);
            let found: Vec<(&str, &str)> = runs.iter().map(|(text, features)| (text.as_str(), features.as_str())).collect();
            assert_eq!(found, wanted, "{text}");
            assert_eq!(glyphs(&t), glyphs(&line(family, text, features)), "{text}");
        }
    }

    /// Characters in forms of different features take a run of each.
    #[test]
    fn a_line_with_two_features_has_a_run_of_each() {
        let mut file = line(SANS, "Caps ", &["smcp"]);
        file.runs.extend(line(SANS, "1984", &["onum"]).runs);
        let mut t = line(SANS, "Caps 1984", &[]);
        assert!(set_forms(&mut t, &forms(&file)));
        assert_eq!(runs(&t), [("Caps".to_string(), "smcp".to_string()), (" ".into(), String::new()), ("1984".into(), "onum".into())]);
        assert_eq!(glyphs(&t), glyphs(&file));
    }

    /// A form that no feature of a character style gives is set as the glyph itself, each character
    /// in a run of its own: capitals drawn as small capitals, twice the same one.
    #[test]
    fn a_form_without_a_style_feature_takes_its_glyph() {
        let face = FontDb::global().face(SANS, "Regular").expect("a bundled face");
        let small: Vec<FeatureGlyph> =
            face.feature_glyphs(&[face.glyph_for('H')]).glyphs.into_iter().filter(|g| g.features == [(*b"c2sc", 1)]).collect();
        assert_eq!(small.len(), 1, "one small capital of H");
        let form = Arc::new(DrawnForm::of((1, 0), &face, "H", &in_file_space(&face, small[0].gid), &FormSearch::new()).expect("a form of H"));
        assert_eq!(form.sets, Vec::<Vec<String>>::new());
        let mut t = line(SANS, "HHa", &[]);
        let usual = glyphs(&t);
        // The last one is of another character than the line has there.
        assert!(!set_forms(&mut t, &BTreeMap::from([(0, form.clone()), (1, form.clone()), (2, form)])));
        assert_eq!(glyphs(&t), [Some(small[0].gid), Some(small[0].gid), usual[2]]);
        assert_eq!(runs(&t).into_iter().map(|(text, _)| text).collect::<Vec<_>>(), ["H", "H", "a"]);
    }

    /// A search for the forms of `left` glyphs at most.
    fn search_of(left: usize) -> FormSearch {
        FormSearch { left: Cell::new(left), ..FormSearch::new() }
    }

    /// A glyph is no form of its character when the face draws it so by default, when it is another
    /// character's, and when it is empty. Only the glyphs looked for among those of the features count
    /// toward the searches, and without any left no form is found.
    #[test]
    fn a_glyph_is_a_form_only_by_its_outline() {
        let face = FontDb::global().face(SANS, "Regular").expect("a bundled face");
        let own = in_file_space(&face, face.glyph_for('1'));
        let search = search_of(3);
        for (text, outline, after, what) in [
            ("1", &own, 3, "the usual glyph"),
            ("1", &BezPath::new(), 3, "a blank glyph"),
            ("", &own, 3, "no character"),
            ("123456789", &own, 3, "more characters than a ligature has"),
            ("2", &own, 2, "another character's glyph"),
        ] {
            assert!(DrawnForm::of((1, 0), &face, text, outline, &search).is_none(), "{what}");
            assert_eq!(search.left.get(), after, "{what}: searches left");
        }
        let given = face.feature_glyphs(&[face.glyph_for('1')]).glyphs;
        let figure = given.iter().find(|g| g.features == [(*b"onum", 1)]).expect("an old style figure");
        let drawn = in_file_space(&face, figure.gid);
        for (left, wanted, cut_short) in [(1, Some(vec!["onum".to_string()]), false), (0, None, true)] {
            let search = search_of(left);
            let form = DrawnForm::of((1, 0), &face, "1", &drawn, &search);
            assert_eq!(form.as_ref().and_then(|form| form.sets.first().cloned()), wanted, "{left} searches");
            assert_eq!(search.is_cut_short(), cut_short, "{left} searches");
            assert!(form.is_none_or(|form| !form.is_vertical()), "it is no form of vertical type");
        }
    }

    /// A glyph of a font is looked for once for the same characters, and what was found stays known after the
    /// last search.
    #[test]
    fn a_glyph_is_looked_for_once() {
        let face = FontDb::global().face(SANS, "Regular").expect("a bundled face");
        let figure = |c: char| {
            let given = face.feature_glyphs(&[face.glyph_for(c)]).glyphs.into_iter().find(|g| g.features == [(*b"onum", 1)]);
            in_file_space(&face, given.expect("an old style figure").gid)
        };
        let search = search_of(1);
        let finds = |glyph: u32, c: char| search.find((7, glyph), &face, &c.to_string(), || figure(c)).is_some();
        assert_eq!([finds(1, '1'), finds(1, '1'), search.is_cut_short()], [true, true, false]);
        assert_eq!([finds(2, '2'), search.is_cut_short(), finds(1, '1')], [false, true, true]);
    }

    /// A discretionary ligature offers its feature alone before offering it with standard ligatures disabled.
    #[test]
    fn a_discretionary_ligature_offers_sets_with_and_without_standard_ligatures() {
        use vectorcraft_text::test_fonts::{SUBSTITUTIONS_IN_TEXT_FAMILY, substitutions_in_text_font};
        let db = FontDb::global();
        db.add_font(substitutions_in_text_font().expect("the test font builds"));
        let face = db.face(SUBSTITUTIONS_IN_TEXT_FAMILY, "Regular").expect("the test face");
        let outline = in_file_space(&face, face.glyph_for('W'));
        let form = DrawnForm::of((1, 0), &face, "fi", &outline, &FormSearch::new()).expect("the discretionary ligature");
        assert_eq!(form.sets, [vec!["dlig".to_string()], vec!["-liga".to_string(), "dlig".to_string()]]);
    }

    /// A contextual form missing from the layout takes its glyph. A form already drawn needs no
    /// setting. A missing ligature keeps its text and reports a loss. A line whose syllables may need
    /// reordering leaves the default forms to the look at the finished line, which finds a glyph of its own
    /// for each of them.
    #[test]
    fn forms_from_default_features_are_checked_against_the_layout() {
        use vectorcraft_text::test_fonts::{SUBSTITUTIONS_IN_TEXT_FAMILY, substitutions_in_text_font};
        let db = FontDb::global();
        db.add_font(substitutions_in_text_font().expect("the test font builds"));
        let face = db.face(SUBSTITUTIONS_IN_TEXT_FAMILY, "Regular").expect("the test face");
        let contextual_gid = face.glyph_for('C');
        let form = |text, gid| {
            let form = DrawnForm::of((1, 0), &face, text, &in_file_space(&face, gid), &FormSearch::new()).expect("a form");
            assert!(form.by_default, "{text}");
            BTreeMap::from([(0, Arc::new(form))])
        };
        let contextual = form("a", contextual_gid);
        let mut isolated = line(SUBSTITUTIONS_IN_TEXT_FAMILY, "a", &[]);
        assert_eq!(glyphs(&isolated), [Some(face.glyph_for('a'))]);
        assert!(set_forms(&mut isolated, &contextual));
        assert_eq!(isolated.plain_text(), "a");
        assert_eq!(isolated.first_style().glyph_alternate, Some(face.choice('a', contextual_gid)));
        assert_eq!(glyphs(&isolated), [Some(contextual_gid)]);

        for text in ["ab", "a\u{093F}"] {
            let mut t = line(SUBSTITUTIONS_IN_TEXT_FAMILY, text, &[]);
            let before = t.runs.clone();
            if text == "ab" {
                assert_eq!(glyphs(&t)[0], Some(contextual_gid));
            }
            assert!(set_forms(&mut t, &contextual), "{text}");
            assert_eq!(t.runs, before, "{text}");
            assert_eq!(unchecked_forms(&t, &contextual).len(), usize::from(text != "ab"), "{text}");
        }
        let before_b = &contextual[&0];
        for (text, count, drawn) in [
            ("ab \u{0915}\u{093F}", 1, true),
            ("a \u{0915}\u{093F}", 1, false),
            ("abab \u{0915}\u{093F}", 2, true),
            ("aba \u{0915}\u{093F}", 2, false),
        ] {
            let t = line(SUBSTITUTIONS_IN_TEXT_FAMILY, text, &[]);
            let unchecked = unchecked_forms(&t, &(0..count).map(|i| (i, before_b.clone())).collect());
            assert_eq!((unchecked.len(), draws_forms(&t, &unchecked)), (count, drawn), "{text:?}");
        }

        let mut disabled = line(SUBSTITUTIONS_IN_TEXT_FAMILY, "cb", &["-liga"]);
        let before = disabled.runs.clone();
        let ligature_gid = face.glyph_for('V');
        assert!(!glyphs(&disabled).contains(&Some(ligature_gid)));
        assert!(!set_forms(&mut disabled, &form("cb", ligature_gid)));
        assert_eq!(disabled.plain_text(), "cb");
        assert_eq!(disabled.runs, before);
    }

    /// A form found in one version of a font is set in a line of another version, whose glyph draws the same
    /// outline.
    #[test]
    fn a_form_is_set_in_another_version_of_its_face() {
        use vectorcraft_text::test_fonts::named_copy;
        const FAMILY: &str = "Form Versiontest Sans";
        let db = FontDb::global();
        for version in ["Version 1.000", "Version 2.000"] {
            db.add_font(named_copy(false, (FAMILY, "Regular", version, "FormVersiontestSans-Regular")).expect("the test font builds"));
        }
        let own = db.face(FAMILY, "Regular").expect("the test face");
        let other = db.versions(&own).into_iter().find(|face| face.id() != own.id()).expect("the other version");
        let forms = forms(&line(FAMILY, "No 1984", &["onum"]));
        let wanted: Vec<_> = forms.values().cloned().collect();
        let mut t = line(FAMILY, "No 1984", &[]);
        t.runs[0].style.font_version = Some(other.version.clone());
        assert!(!draws_forms(&t, &wanted), "the usual figures");
        assert!(set_forms(&mut t, &forms));
        assert_eq!(runs(&t), [("No ".to_string(), String::new()), ("1984".into(), "onum".into())]);
        assert!(draws_forms(&t, &wanted), "the old style figures");
    }

    /// The form that one version of a font gives becomes that of another version, with the feature it has there.
    /// A face without the form leaves it as it is.
    #[test]
    fn a_form_becomes_the_one_of_another_version() {
        use vectorcraft_text::test_fonts::{SOURCE_SANS, Substitution, with_features};
        const FAMILY: &str = "Form Featuretest Sans";
        let db = FontDb::global();
        let [older, newer] = [("Version 1.000", b"dlig"), ("Version 2.000", b"ss01")].map(|(version, feature)| {
            let names = (FAMILY, "Regular", version, "FormFeaturetestSans-Regular");
            let font = with_features(SOURCE_SANS, names, &[(feature, &[0])], &[Substitution::Ligature("qx", 'Q')]);
            db.add_font(font.expect("the test font builds"));
            let face = db.face(FAMILY, "Regular").expect("the test face");
            db.versions(&face).into_iter().find(|face| face.version == version).expect("the version")
        });
        let search = FormSearch::new();
        let outline = in_file_space(&older, older.glyph_for('Q'));
        let mut form = search.find((1, 9), &older, "qx", || outline).expect("the ligature");
        let told = |form: &DrawnForm| (form.font(), form.face.id(), form.sets.first().cloned());
        assert_eq!(told(&form), (1, older.id(), Some(vec!["dlig".to_string()])));
        for face in [newer.clone(), db.face(SANS, "Regular").expect("a bundled face")] {
            search.take_face(&mut form, &face);
            assert_eq!(told(&form), (1, newer.id(), Some(vec!["ss01".to_string()])), "after {}", face.family);
        }
    }

    /// A mark that one version of a font has as a form for a column and another version draws by default is moved by
    /// the version that it was not placed with. No form of it was looked for in that version before.
    #[test]
    fn a_mark_is_moved_by_a_version_that_draws_it_by_default() {
        use vectorcraft_text::test_fonts::{Substitution, upright_punctuation_font, vertical_punctuation_font, with_features};
        const FAMILY: &str = "Form Defaulttest Sans";
        let db = FontDb::global();
        // The form of the exclamation mark, and of the question mark.
        let forms = [Substitution::Single(&[('!', 'I')]), Substitution::Single(&[('?', 'J')])];
        let [in_form, by_default] = [("Version 1.000", vertical_punctuation_font(false), 0), ("Version 2.000", upright_punctuation_font(), 1)].map(
            |(version, base, lookup)| {
                let names = (FAMILY, "Regular", version, "FormDefaulttestSans-Regular");
                let font = with_features(&base.expect("the base font builds"), names, &[(b"vert", &[lookup])], &forms);
                db.add_font(font.expect("the test font builds"));
                let face = db.face(FAMILY, "Regular").expect("the test face");
                db.versions(&face).into_iter().find(|face| face.version == version).expect("the version")
            },
        );
        let outline = || in_file_space(&in_form, in_form.glyph_for('I'));
        let form = FormSearch::new().find((1, 9), &in_form, "！", outline).expect("the form for a column");
        assert!(form.is_vertical(), "a cell in a column");
        for (placed, same, other) in [(Some(&form), &in_form, &by_default), (None, &by_default, &in_form)] {
            let search = FormSearch::new();
            search.note_placed((1, 9), "！", placed, outline);
            let moved = [(1, same), (1, other), (2, other)].map(|(font, face)| search.is_moved_by(font, face));
            assert_eq!(moved, [false, true, false], "placed with {}", same.version);
        }
    }

    /// A ligature that a feature gives by itself only after another letter, and with a second feature anywhere,
    /// takes the first one where that draws it and both of them elsewhere.
    #[test]
    fn a_ligature_takes_a_second_feature_where_one_does_not_draw_it() {
        use vectorcraft_text::test_fonts::{SOURCE_SANS, Substitution, with_features};
        const FAMILY: &str = "Ligature Pairtest Sans";
        let lookups = [
            Substitution::After('x', "ab", 3),
            Substitution::Single(&[('a', 'A'), ('b', 'B')]),
            Substitution::Ligature("AB", 'K'),
            Substitution::Ligature("ab", 'K'),
        ];
        let names = (FAMILY, "Regular", "Version 1.000", "LigaturePairtestSans-Regular");
        let font = with_features(SOURCE_SANS, names, &[(b"dlig", &[2]), (b"smcp", &[0, 1])], &lookups);
        FontDb::global().add_font(font.expect("the test font builds"));
        let face = FontDb::global().face(FAMILY, "Regular").expect("the test face");
        let outline = in_file_space(&face, face.glyph_for('K'));
        let form = Arc::new(DrawnForm::of((1, 0), &face, "ab", &outline, &FormSearch::new()).expect("the ligature"));
        for (text, at, features) in [("xab", 1, "smcp"), ("ab", 0, "dlig smcp")] {
            let mut t = line(FAMILY, text, &[]);
            assert!(set_forms(&mut t, &BTreeMap::from([(at, form.clone())])), "{text}");
            assert_eq!(runs(&t), [(text.to_string(), features.to_string())]);
        }
    }

    /// A form behind more alternates of its character than a search lists is not found, and the search tells
    /// that it came to a limit.
    #[test]
    fn a_form_behind_many_alternates_cuts_the_search_short() {
        use vectorcraft_text::test_fonts::{SOURCE_SANS, Substitution, with_features};
        let alternates: [Vec<u16>; 3] = [(1200..1600).collect(), (1600..2000).collect(), (2000..2400).collect()];
        let [first, second, third] = alternates.each_ref().map(|glyphs| Substitution::Alternates('a', glyphs));
        let lookups = [first, second, third, Substitution::Single(&[('a', 'K')])];
        let many: [(&[u8; 4], &[u16]); _] = [(b"aalt", &[0]), (b"salt", &[1]), (b"ss01", &[2]), (b"ss02", &[3])];
        for (family, features, found) in [("Few Alternatestest Sans", &many[3..], true), ("Many Alternatestest Sans", &many[..], false)] {
            let names = (family, "Regular", "Version 1.000", "AlternatestestSans-Regular");
            FontDb::global().add_font(with_features(SOURCE_SANS, names, features, &lookups).expect("the test font builds"));
            let face = FontDb::global().face(family, "Regular").expect("the test face");
            let search = FormSearch::new();
            let form = search.find((1, 9), &face, "a", || in_file_space(&face, face.glyph_for('K')));
            assert_eq!((form.is_some(), search.is_cut_short()), (found, !found), "{family}");
        }
    }

    /// Each form of a line needs a glyph of its own, whichever form is looked at first: a form that two kinds of
    /// glyphs draw leaves the one kind that draws another form to that one.
    #[test]
    fn each_form_of_a_line_needs_a_glyph_of_its_own() {
        use vectorcraft_text::test_fonts::{SUBSTITUTIONS_IN_TEXT_FAMILY, substitutions_in_text_font};
        // How many forms there are of each kind with the kinds of glyphs that draw them, and how many glyphs there
        // are of each kind.
        type Row = (&'static [(usize, &'static [usize])], &'static [usize], bool);
        let rows: [Row; _] = [
            (&[], &[], true),
            (&[(1, &[])], &[3], false),
            (&[(1, &[0])], &[0], false),
            (&[(2, &[0])], &[1, 5], false),
            (&[(1, &[0]), (1, &[0, 1])], &[1, 0], false),
            (&[(1, &[0]), (1, &[0, 1])], &[1, 1], true),
            (&[(2, &[0]), (2, &[0, 1])], &[3, 1], true),
            (&[(2, &[0]), (3, &[0, 1])], &[3, 1], false),
            (&[(1, &[0]), (1, &[0, 1]), (1, &[1, 2])], &[1, 1, 1], true),
            (&[(1, &[0]), (1, &[0, 1]), (1, &[1, 2])], &[1, 1, 0], false),
        ];
        for (forms, glyphs, wanted) in rows {
            let mut forms: Vec<(usize, Vec<usize>)> = forms.iter().map(|(count, kinds)| (*count, kinds.to_vec())).collect();
            for order in ["first to last", "last to first"] {
                assert_eq!(each_has_one(&forms, glyphs.to_vec()), wanted, "{forms:?} of {glyphs:?}, {order}");
                forms.reverse();
            }
        }

        FontDb::global().add_font(substitutions_in_text_font().expect("the test font builds"));
        let face = FontDb::global().face(SUBSTITUTIONS_IN_TEXT_FAMILY, "Regular").expect("the test face");
        let [contextual, ligature] = ['C', 'V'].map(|c| face.glyph_for(c));
        let form = |gids: Vec<u32>| {
            let form = DrawnForm::of((1, 0), &face, "a", &in_file_space(&face, contextual), &FormSearch::new()).expect("the contextual form");
            Arc::new(DrawnForm { gids, ..form })
        };
        let forms = [form(vec![contextual]), form(vec![contextual.min(ligature), contextual.max(ligature)])];
        let reversed = [forms[1].clone(), forms[0].clone()];
        // The font draws its contextual form before a b, and the ligature for "cb".
        for (text, drawn) in [("ab", false), ("cb", false), ("abab", true), ("abcb", true)] {
            let t = line(SUBSTITUTIONS_IN_TEXT_FAMILY, text, &[]);
            assert_eq!([draws_forms(&t, &forms), draws_forms(&t, &reversed)], [drawn; 2], "{text}");
        }
    }

    /// A ligature that no style feature can draw leaves its text in place and reports a missing form.
    #[test]
    fn an_unavailable_ligature_keeps_its_text() {
        use vectorcraft_text::test_fonts::{TYPED_LIGATURES_FAMILY, source_sans_gid, typed_ligatures_font};
        let db = FontDb::global();
        db.add_font(typed_ligatures_font(TYPED_LIGATURES_FAMILY).expect("the test font builds"));
        let face = db.face(TYPED_LIGATURES_FAMILY, "Regular").expect("the test face");
        let gid = u32::from(source_sans_gid('T').expect("the source glyph"));
        let outline = in_file_space(&face, gid);
        let form = DrawnForm::of((1, 0), &face, "zz", &outline, &FormSearch::new()).expect("the historical ligature");
        assert!(form.sets.is_empty());
        let mut t = line(TYPED_LIGATURES_FAMILY, "xzz", &[]);
        let before = runs(&t);
        assert!(!set_forms(&mut t, &BTreeMap::from([(1, Arc::new(form))])));
        assert_eq!(runs(&t), before);
    }

    /// The form of a mark for vertical type has the cell that vertical layout gives it, from the font's
    /// vertical metrics when it has them. A glyph that layout does not draw there upright has none: the
    /// usual glyph of the mark, and a letter, which lies on its side.
    #[test]
    fn a_form_of_vertical_type_has_its_cell() {
        use vectorcraft_text::test_fonts::{TALL_PUNCTUATION_FAMILY, VERTICAL_PUNCTUATION_FAMILY, tall_punctuation_font, vertical_punctuation_font};
        // The cells of the tall font have their centers 0.40 em above the baseline and its column runs 0.38 em
        // above it, so a mark stands 0.02 em to the right of the middle of the column.
        for (font, family, top, advance, right) in [
            (vertical_punctuation_font(true), VERTICAL_PUNCTUATION_FAMILY, 880.0, 1000.0, 0.0),
            (tall_punctuation_font(), TALL_PUNCTUATION_FAMILY, 1100.0, 1400.0, 20.0),
        ] {
            FontDb::global().add_font(font.expect("the test font builds"));
            let face = FontDb::global().face(family, "Regular").expect("the test face");
            let mark = face.glyph_for('I');
            let form = DrawnForm::of((1, 0), &face, "！", &in_file_space(&face, mark), &FormSearch::new()).expect("the vertical form");
            let cell = form.column.expect("a cell");
            let center = face.advance(mark) * 500.0 / face.units_per_em() - right;
            assert!(cell.top.distance(Point::new(center, top)) < 0.01 && (cell.advance - advance).abs() < 0.01, "{family}: {cell:?}");
            let placed = form.upright(Affine::new([0.02, 0.0, 0.0, -0.02, 50.0, 90.0]), 20.0, 10.0).expect("a place in the column");
            assert!(placed.top.distance(Point::new(50.0 + center * 0.02, 90.0 - top * 0.02)) < 1e-3, "{family}: {placed:?}");
            let expected = Vec2::new(10.0, advance * 0.02);
            assert!(placed.advance.is_some_and(|advance| (advance - expected).hypot() < 1e-3), "{family}: {placed:?}");
            assert_eq!(ColumnCell::of(&face, "！", &[face.glyph_for('！')]), None, "{family}: the level form");
            assert_eq!(ColumnCell::of(&face, "L", &[face.glyph_for('L')]), None, "{family}: a letter on its side");
        }
    }

    /// All the glyphs of a character are compared: one with a mark of its own is not drawn as the letter alone.
    #[test]
    fn every_glyph_of_a_character_is_compared() {
        let plain = line(SANS, "x", &[]);
        let forms = BTreeMap::new();
        let alone = Line::of(&plain, &forms, false);
        let marked = Drawn::of(&line(SANS, "x\u{323}", &[]));
        assert_eq!(marked.glyphs(0).count(), 2, "the letter and its mark");
        assert_eq!([alone.alike(0, &marked), alone.alike(0, &Drawn::of(&plain))], [false, true]);
    }
}
