//! Composite fonts (Type › Composite Fonts…) in the font database: each is listed first in the
//! font menus and resolves to its base (Kanji) font, and layout sets each character of type in one
//! in the font of the custom character set that lists it, else of its class
//! ([`FontDb::composite_split`]).

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::marker::PhantomData;
use std::ops::Range;
use std::sync::Weak;
use std::sync::atomic::{AtomicU64, Ordering};

use unicode_segmentation::UnicodeSegmentation;
use vectorcraft_doc::text::CompositeClasses;
use vectorcraft_doc::{CharClass, CharStyle, CompositeClass, CompositeFont, CompositePart, Digits, TextObject, TextRun};

use super::face::FALLBACK_FAMILY;
use super::{Arc, FontDb, FontFace, FontMatch, FontWait};

/// A face [`FontDb::resolve`] found and how it matched.
type Resolved = Option<(Arc<FontFace>, FontMatch)>;

/// The base class: type without characters and anything no part names takes its part.
const KANJI: CompositeClass = CompositeClass::Fixed(CharClass::Kanji);

/// The same consecutive grapheme-class ranges used to construct composite runs, without
/// allocating or cloning their styles. Ruby's preflight uses the count to bound those clones.
fn composite_run_ranges<'a>(text: &'a str, lookup: &'a CompositeClasses) -> impl Iterator<Item = (Range<usize>, CompositeClass)> + 'a {
    let mut graphemes = text.grapheme_indices(true).peekable();
    std::iter::from_fn(move || {
        let (start, first) = graphemes.next()?;
        let class = first.chars().next().map_or(KANJI, |c| lookup.of(c));
        let mut end = start + first.len();
        while let Some(&(at, next)) = graphemes.peek() {
            let next_class = next.chars().next().map_or(KANJI, |c| lookup.of(c));
            if next_class != class {
                break;
            }
            let next_len = next.len();
            graphemes.next();
            end = at + next_len;
        }
        Some((start..end, class))
    })
}

/// Lookups of the custom character sets of composite fonts, by the address of the font's `Arc`,
/// each with a weak reference that tells when that font has gone and the address may be reused.
pub(super) type CustomClasses = HashMap<usize, (Weak<CompositeFont>, Arc<CompositeClasses>)>;

thread_local! {
    /// The composite fonts the guards of this thread lend ([`FontDb::lend_composite_fonts`]), the
    /// latest loan last. Only the latest loan of a database is looked in.
    static LENT: RefCell<Vec<Loan>> = const { RefCell::new(Vec::new()) };
}

/// The number of the next loan.
static NEXT_LOAN: AtomicU64 = AtomicU64::new(1);

/// Run `f` on a thread with a deep stack ([`vectorcraft_doc::depth::with_deep_stack`]), with the
/// composite fonts the guards of this thread lend lent there too: a file read under a guard is
/// measured in the same fonts on that thread. This thread's [`FontWait`] is in effect there.
pub fn with_deep_stack<T: Send>(f: impl Fn() -> T + Sync) -> T {
    let (loans, wait) = (loans_here(), FontWait::current());
    vectorcraft_doc::depth::with_deep_stack(|| run_with(&loans, &wait, &f))
}

/// [`with_deep_stack`] for work that can't run on a stack that is too small for it: refused
/// ([`vectorcraft_doc::depth::NoDeepStack`]) where no such thread can be started, and not run.
pub fn try_with_deep_stack<T: Send>(f: impl Fn() -> T + Sync) -> Result<T, vectorcraft_doc::depth::NoDeepStack> {
    let (loans, wait) = (loans_here(), FontWait::current());
    vectorcraft_doc::depth::try_with_deep_stack(|| run_with(&loans, &wait, &f))
}

/// The composite fonts that the guards of this thread lend.
fn loans_here() -> Vec<Loan> {
    LENT.try_with(|l| l.borrow().clone()).unwrap_or_default()
}

/// `f`, with `loans` lent and `wait` in effect on this thread.
fn run_with<T>(loans: &[Loan], wait: &FontWait, f: &impl Fn() -> T) -> T {
    let _wait = wait.clone().enter();
    let _lent: Vec<LentCompositeFonts> = loans.iter().map(LentCompositeFonts::again).collect();
    f()
}

/// The composite fonts one guard lends, on the thread that made it.
#[derive(Clone)]
struct Loan {
    /// The lending database's [`FontDb::id`].
    db: u64,
    /// Tells this loan from the others.
    number: u64,
    /// The fonts, by lowercased name.
    fonts: HashMap<String, Arc<CompositeFont>>,
    /// The database's generation when they were lent, when they were then exactly the fonts the
    /// database holds: each the font it holds by its name, and none it holds left out.
    same_at: Option<u64>,
    /// A number for the definitions lent: loans of the same definitions have the same one.
    print: u64,
}

/// Feed composite font `f`'s name, parts and custom character sets to `h`.
fn hash_font(f: &CompositeFont, h: &mut DefaultHasher) {
    f.name.hash(h);
    let p = &f.parts;
    for part in [&p.kanji, &p.kana, &p.punctuation, &p.symbols, &p.roman, &p.numerals] {
        hash_part(part, h);
    }
    f.custom.len().hash(h);
    for s in &f.custom {
        (&s.name, &s.characters).hash(h);
        hash_part(&s.part, h);
    }
}

/// Feed part `part`'s font and values to `h`.
fn hash_part(part: &CompositePart, h: &mut DefaultHasher) {
    (&part.font, &part.style, part.scale_at_center).hash(h);
    for v in [part.size, part.baseline, part.h_scale, part.v_scale] {
        v.to_bits().hash(h);
    }
}

/// How a composite font draws some text ([`FontDb::composite_coverage`]).
#[derive(Clone, Debug)]
pub struct CompositeCoverage {
    /// The worst match among the parts that draw it.
    pub status: FontMatch,
    /// The face of the first part with that match.
    pub face: Option<Arc<FontFace>>,
    /// The characters whose part's face lacks them.
    pub lacking: Vec<char>,
}

impl FontDb {
    /// Make `font` available by its name, in place of a composite font of that name (any case).
    /// The font menus and anything else that lists fonts change only when the definition does.
    /// Whether it did. While a guard lends composite fonts ([`FontDb::lend_composite_fonts`]), the
    /// guard's thread uses the fonts it lends and not this one.
    pub fn set_composite_font(&self, font: &CompositeFont) -> bool {
        let key = font.name.to_lowercase();
        #[cfg(any(test, feature = "test-fonts"))]
        let _change = crate::test_fonts::font_change();
        {
            let mut map = self.composites.write().unwrap_or_else(|e| e.into_inner());
            if map.get(&key).is_some_and(|f| **f == *font) {
                return false;
            }
            map.insert(key, Arc::new(font.clone()));
        }
        self.changed();
        true
    }

    /// Forget the composite font named `name` (any case). Whether there was one.
    pub fn remove_composite_font(&self, name: &str) -> bool {
        #[cfg(any(test, feature = "test-fonts"))]
        let _change = crate::test_fonts::font_change();
        let removed = self.composites.write().unwrap_or_else(|e| e.into_inner()).remove(&name.to_lowercase()).is_some();
        if removed {
            self.changed();
        }
        removed
    }

    /// The composite font named `name` (any case). While a guard of this thread lends a document's
    /// composite fonts ([`FontDb::lend_composite_fonts`]), the one the latest such guard lends, and
    /// `None` when that document does not define the name, also when the database or an earlier
    /// guard holds one of that name. Otherwise the one the database holds.
    pub fn composite_font(&self, name: &str) -> Option<Arc<CompositeFont>> {
        if self.lends() {
            return self.lent_font(&name.to_lowercase());
        }
        let map = self.composites.read().unwrap_or_else(|e| e.into_inner());
        if map.is_empty() {
            return None;
        }
        map.get(&name.to_lowercase()).cloned()
    }

    /// The names of the composite fonts [`FontDb::composite_font`] finds on this thread, sorted:
    /// those the latest guard of this thread lends, else those the database holds.
    pub(super) fn composite_names_in_use(&self) -> Vec<String> {
        if !self.lends() {
            return self.composite_font_names();
        }
        let mut v: Vec<String> = LENT
            .try_with(|l| {
                let loans = l.borrow();
                let latest = loans.iter().rev().find(|loan| loan.db == self.id);
                latest.into_iter().flat_map(|loan| loan.fonts.values()).map(|f| f.name.clone()).collect()
            })
            .unwrap_or_default();
        v.sort_by_key(|n| n.to_lowercase());
        v
    }

    /// Whether a guard of this thread lends composite fonts of this database.
    pub(super) fn lends(&self) -> bool {
        LENT.try_with(|l| l.borrow().iter().any(|loan| loan.db == self.id)).unwrap_or(false)
    }

    /// The composite font named `key` (lowercased) that the latest guard of this thread lending
    /// composite fonts of this database lends.
    fn lent_font(&self, key: &str) -> Option<Arc<CompositeFont>> {
        LENT.try_with(|l| l.borrow().iter().rev().find(|loan| loan.db == self.id).and_then(|loan| loan.fonts.get(key).cloned())).ok().flatten()
    }

    /// [`FontDb::generation`] on this thread, from the database's own generation `g`: `g` while no
    /// guard of this thread lends composite fonts of this database, or while the latest one lends
    /// exactly the fonts the database held when it was lent and the database has not changed since,
    /// else a number made from `g` and the definitions lent, so what was laid out in one document's
    /// definitions is not taken for another's.
    pub(super) fn lent_generation(&self, g: u64) -> u64 {
        LENT.try_with(|l| match l.borrow().iter().rev().find(|loan| loan.db == self.id) {
            Some(loan) if loan.same_at != Some(g) => {
                let mut h = DefaultHasher::new();
                g.hash(&mut h);
                loan.print.hash(&mut h);
                // The database's generations count up from 0 and never reach the top bit.
                h.finish() | 1 << 63
            }
            _ => g,
        })
        .unwrap_or(g)
    }

    /// The face composite font `name` sets character `c` in (its custom set's or its class's
    /// part's), and whether that part's font is missing. `None` when `name` is no composite font.
    pub fn composite_face(&self, name: &str, c: char) -> Option<(bool, u32)> {
        self.composite_resolve(name, c).map(|(face, m)| (m == FontMatch::Missing, face.id()))
    }

    /// [`FontDb::composite_resolve`] for the character at byte `at` of run text `text`: the part of
    /// the grapheme cluster that holds it, by the cluster's first character, as layout sets it.
    pub fn composite_resolve_at(&self, name: &str, text: &str, at: usize) -> Option<(Arc<FontFace>, FontMatch)> {
        let first = text.grapheme_indices(true).take_while(|(i, _)| *i <= at).last().and_then(|(_, g)| g.chars().next())?;
        self.composite_resolve(name, first)
    }

    /// The face composite font `name` sets character `c` in (its custom set's or its class's
    /// part's), and how that part's font matched ([`FontDb::resolve`]). `None` when `name` is no
    /// composite font, or no font at all is loaded.
    pub fn composite_resolve(&self, name: &str, c: char) -> Option<(Arc<FontFace>, FontMatch)> {
        let f = self.composite_font(name)?;
        let (family, style) = self.part_font(&f, self.composite_class(&f, c));
        self.resolve(&family, &style)
    }

    /// Where composite font `f` sets character `c`: the last custom set that lists it, else its
    /// class. The lookup of `f`'s sets is built once and kept while `f` lives.
    fn composite_class(&self, f: &Arc<CompositeFont>, c: char) -> CompositeClass {
        if f.custom.is_empty() {
            return CompositeClass::Fixed(CharClass::of(c));
        }
        self.custom_lookup(f).of(c)
    }

    /// Number of runs `composite_split` would create for one nonempty reading piece. `None`
    /// means the family is not an active composite font.
    /// The number of runs for an already resolved font while a document loan keeps the provider
    /// definition stable through Ruby preflight and the later composite split. Without that loan,
    /// callers must use a conservative bound because the global setting can change in between.
    pub(crate) fn composite_run_count_for_font(&self, f: &Arc<CompositeFont>, text: &str) -> Option<usize> {
        if !self.lends() {
            return None;
        }
        let lookup = self.custom_lookup(f);
        Some(composite_run_ranges(text, &lookup).count().max(1))
    }

    /// The lookup of composite font `f`'s custom character sets, built when first asked for.
    fn custom_lookup(&self, f: &Arc<CompositeFont>) -> Arc<CompositeClasses> {
        if f.custom.is_empty() {
            return Arc::default();
        }
        let key = Arc::as_ptr(f) as usize;
        let mut cache = self.custom_classes.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((font, lookup)) = cache.get(&key)
            && font.upgrade().is_some_and(|g| Arc::ptr_eq(&g, f))
        {
            return lookup.clone();
        }
        cache.retain(|_, (font, _)| font.strong_count() > 0);
        let lookup = Arc::new(f.classes());
        cache.insert(key, (Arc::downgrade(f), lookup.clone()));
        lookup
    }

    /// The fonts (family, style) composite font `name` sets `text` in: those of the parts its
    /// grapheme clusters fall in (each by its first character, as layout splits them), each once,
    /// in the order first used; the Kanji part's for empty text. Control characters, such as line
    /// breaks, draw no glyph and don't count, so text of them alone has none. The list markers and tab
    /// leaders drawn at them are in [`FontDb::composite_control_fonts`]. `None` when `name` is no
    /// composite font.
    pub fn composite_fonts_for(&self, name: &str, text: &str) -> Option<Vec<(String, String)>> {
        let f = self.composite_font(name)?;
        let lookup = self.custom_lookup(&f);
        let mut classes: Vec<CompositeClass> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for g in text.graphemes(true).filter(|g| !g.chars().all(char::is_control)) {
            let c = g.chars().next().map_or(KANJI, |c| lookup.of(c));
            if seen.insert(c) {
                classes.push(c);
            }
        }
        if text.is_empty() {
            classes.push(KANJI);
        }
        let mut fonts: Vec<(String, String)> = Vec::with_capacity(classes.len());
        for c in classes {
            let font = self.part_font(&f, c);
            if !fonts.contains(&font) {
                fonts.push(font);
            }
        }
        Some(fonts)
    }

    /// The font (family, style) of the part that composite font `name` sets character `c` in, control
    /// characters included. `None` when `name` is no composite font.
    pub(crate) fn composite_part_of(&self, name: &str, c: char) -> Option<(String, String)> {
        let f = self.composite_font(name)?;
        Some(self.part_font(&f, self.composite_class(&f, c)))
    }

    /// How composite font `name` draws the runs of text `texts` (each split into grapheme clusters
    /// on its own, as layout splits runs): the worst match among the parts their grapheme clusters
    /// fall in (missing, then another style, then exact), the face of the first part with that
    /// match, and the characters (neither whitespace nor control characters, sorted, each once)
    /// that their part's face lacks. `None` when `name` is no composite font.
    pub fn composite_coverage(&self, name: &str, texts: &[&str]) -> Option<CompositeCoverage> {
        self.coverage_of(name, texts, None)
    }

    /// [`FontDb::composite_coverage`] of the characters layout draws in numeral system `digits`:
    /// each grapheme cluster's part is chosen by its own first character, and the part's face is
    /// checked for the cluster's drawn characters ([`crate::drawn_chars`]).
    pub fn composite_drawn_coverage(&self, name: &str, texts: &[&str], digits: Digits) -> Option<CompositeCoverage> {
        self.composite_cased_coverage(name, texts, &CharStyle { digits, ..CharStyle::default() })
    }

    /// [`FontDb::composite_drawn_coverage`] in the numeral system and case setting of `style` (All
    /// Caps, Small Caps): each cluster's part is still chosen by its own first character as typed,
    /// and the part's face is checked for the characters layout draws ([`crate::cased_chars`]).
    pub fn composite_cased_coverage(&self, name: &str, texts: &[&str], style: &CharStyle) -> Option<CompositeCoverage> {
        self.coverage_of(name, texts, Some(style))
    }

    fn coverage_of(&self, name: &str, texts: &[&str], style: Option<&CharStyle>) -> Option<CompositeCoverage> {
        let f = self.composite_font(name)?;
        let rank = |m: FontMatch| match m {
            FontMatch::Exact => 0,
            FontMatch::Style => 1,
            FontMatch::Missing => 2,
        };
        let lookup = self.custom_lookup(&f);
        let mut faces: Vec<(CompositeClass, Resolved)> = Vec::new();
        let mut face_of = |class: CompositeClass| {
            if let Some((_, found)) = faces.iter().find(|(c, _)| *c == class) {
                return found.clone();
            }
            let (family, style) = self.part_font(&f, class);
            let found = self.resolve(&family, &style);
            faces.push((class, found.clone()));
            found
        };
        let mut worst: Option<(FontMatch, Option<Arc<FontFace>>)> = None;
        let mut lacking: Vec<char> = Vec::new();
        let mut graphemes: Vec<&str> = texts.iter().flat_map(|t| t.graphemes(true)).collect();
        if graphemes.is_empty() {
            graphemes.push("");
        }
        let as_typed = CharStyle::default();
        for g in graphemes {
            let class = g.chars().next().map_or(KANJI, |c| lookup.of(c));
            let found = face_of(class);
            let m = found.as_ref().map_or(FontMatch::Missing, |(_, m)| *m);
            if worst.as_ref().is_none_or(|(w, _)| rank(m) > rank(*w)) {
                worst = Some((m, found.as_ref().map(|(face, _)| face.clone())));
            }
            let face = found.as_ref().map(|(face, _)| &**face);
            match style {
                Some(st) => lacking.extend(crate::undrawn_chars(face, g, st)),
                None => lacking.extend(crate::undrawn_chars(face, g, &as_typed).into_iter().filter(|c| !c.is_whitespace())),
            }
        }
        lacking.sort_unstable();
        lacking.dedup();
        let (status, face) = worst.unwrap_or((FontMatch::Exact, None));
        Some(CompositeCoverage { status, face, lacking })
    }

    /// The family type in `family` is stored under when it is set in that font: a composite font's
    /// own name, else the family of the face it resolves to (any name of a family, ヒラギノ角ゴシック,
    /// is stored as its own, Hiragino Sans). `None` when the family isn't available.
    pub fn stored_family(&self, family: &str, style: &str) -> Option<String> {
        if let Some(f) = self.composite_font(family) {
            return Some(f.name.clone());
        }
        match self.resolve(family, style) {
            Some((face, m)) if m != FontMatch::Missing => Some(face.family.clone()),
            _ => None,
        }
    }

    /// Make the composite fonts `fonts` (a document's) the only ones available on this thread while
    /// the returned guard lives: type naming a composite font they do not define is set as in a
    /// missing font, also when the database or an earlier guard of this thread holds one of that
    /// name. An app's session registers the composite fonts of its front document; with the guard, a
    /// document exported without a session, one that is not in front, or one placed in another
    /// document draws its type in its own, also while another thread draws another document that
    /// defines the same name differently, or the session registers another document's. Of fonts
    /// that share a name (in any case), the first is lent. When none of `fonts` is usable and no
    /// guard of this thread lends composite fonts of the database, the guard lends none: type naming
    /// any composite font is set as in a missing font while it lives. When none is usable inside
    /// another guard (a temporary document drawn while a document draws), nothing is lent and that
    /// guard's fonts stay in use; [`FontDb::lend_document_composite_fonts`] lends none there too.
    /// Other threads, and the fonts the database holds and lists, are left as they are. The guard
    /// stays on its thread and ends its loan when it drops, also when the thread unwinds. With no
    /// guard (type laid out on its own), the fonts the database holds are used.
    pub fn lend_composite_fonts(&self, fonts: &[CompositeFont]) -> LentCompositeFonts<'_> {
        self.lend(fonts, false)
    }

    /// [`FontDb::lend_composite_fonts`] for a document that is drawn or measured as itself, also
    /// inside another document's guard (a document placed in another): when it defines no usable
    /// composite font, type naming any composite font is set as in a missing font while the guard
    /// lives.
    pub fn lend_document_composite_fonts(&self, fonts: &[CompositeFont]) -> LentCompositeFonts<'_> {
        self.lend(fonts, true)
    }

    /// Lend the usable fonts of `fonts`. With none, lend an empty set when `always` or when no
    /// guard of this thread lends fonts of this database (and the database holds some), else
    /// nothing.
    fn lend(&self, fonts: &[CompositeFont], always: bool) -> LentCompositeFonts<'_> {
        // A font a document can't use (a value out of range) is not lent: an app leaves it out when
        // it opens the document. One named like an installed family is lent, and type naming it is
        // set in the document's font.
        let usable: Vec<&CompositeFont> = fonts.iter().filter(|f| f.check().is_ok()).collect();
        if usable.is_empty() && !always && (self.lends() || self.composites.read().unwrap_or_else(|e| e.into_inner()).is_empty()) {
            return LentCompositeFonts { number: None, thread: PhantomData };
        }
        let mut lent: HashMap<String, Arc<CompositeFont>> = HashMap::with_capacity(usable.len());
        let mut h = DefaultHasher::new();
        let mut same = true;
        let generation = {
            let map = self.composites.read().unwrap_or_else(|e| e.into_inner());
            for f in usable {
                let key = f.name.to_lowercase();
                if lent.contains_key(&key) {
                    continue;
                }
                hash_font(f, &mut h);
                let font = match map.get(&key) {
                    Some(have) if **have == *f => have.clone(),
                    _ => {
                        same = false;
                        Arc::new(f.clone())
                    }
                };
                lent.insert(key, font);
            }
            // Each lent font is the database's; with as many, none it holds is left out.
            same &= lent.len() == map.len();
            self.own_generation()
        };
        let number = NEXT_LOAN.fetch_add(1, Ordering::Relaxed);
        let loan = Loan { db: self.id, number, fonts: lent, same_at: same.then_some(generation), print: h.finish() };
        let pushed = LENT.try_with(|l| l.borrow_mut().push(loan)).is_ok();
        LentCompositeFonts { number: pushed.then_some(number), thread: PhantomData }
    }

    /// The family and style composite font `f` sets characters of `class` in: its part's (the
    /// Kanji part's for a custom set it doesn't have), or the fallback font's when that part names
    /// a composite font.
    fn part_font(&self, f: &CompositeFont, class: CompositeClass) -> (String, String) {
        let p = f.part(class).unwrap_or(&f.parts.kanji);
        if self.composite_font(&p.font).is_some() { (FALLBACK_FAMILY.to_string(), "Regular".to_string()) } else { (p.font.clone(), p.style.clone()) }
    }

    /// The names of the composite fonts the database holds (not those guards lend), sorted.
    pub fn composite_font_names(&self) -> Vec<String> {
        let mut v: Vec<String> = self.composites.read().unwrap_or_else(|e| e.into_inner()).values().map(|f| f.name.clone()).collect();
        v.sort_by_key(|n| n.to_lowercase());
        v
    }

    /// The family and style that stand for composite font `name` where one font is needed (its
    /// metrics, whether it is missing): its Kanji part's, or the fallback font's when that part
    /// names a composite font too. `None` when `name` is no composite font.
    pub(super) fn composite_base(&self, name: &str) -> Option<(String, String)> {
        let f = self.composite_font(name)?;
        Some(self.part_font(&f, KANJI))
    }

    /// `t` with each run set in a composite font split into runs of one custom character set or
    /// [`CharClass`] each (a set listing a character takes it ahead of its class, the font's last
    /// such set when several do), set in that set's or class's font: its size and baseline shift
    /// from the part's size and baseline (in
    /// percent of the run's size), its scales multiplied by the part's, and Kana scaled at the
    /// center raised so the em box's center stays where it was. Each grapheme cluster goes with
    /// its first character. Also the index of the run of `t` each run came from. `None` when no run
    /// is set in a composite font.
    pub fn composite_split(&self, t: &TextObject) -> Option<(TextObject, Vec<usize>)> {
        if !self.lends() && self.composites.read().unwrap_or_else(|e| e.into_inner()).is_empty() {
            return None;
        }
        let fonts: Vec<Option<Arc<CompositeFont>>> = t
            .runs
            .iter()
            .map(|r| if r.inline.is_some() || r.style.file_font_id.is_some() { None } else { self.composite_font(&r.style.font_family) })
            .collect();
        if fonts.iter().all(Option::is_none) {
            return None;
        }
        let mut runs = Vec::with_capacity(t.runs.len());
        let mut from = Vec::with_capacity(t.runs.len());
        for (i, (r, font)) in t.runs.iter().zip(&fonts).enumerate() {
            let Some(font) = font else {
                runs.push(r.clone());
                from.push(i);
                continue;
            };
            let lookup = self.custom_lookup(font);
            let ranges = composite_run_ranges(&r.text, &lookup);
            let mut any = false;
            for (range, class) in ranges {
                any = true;
                runs.push(self.composite_run(r.text.get(range).unwrap_or_default(), r, font, class));
                from.push(i);
            }
            if !any {
                runs.push(self.composite_run("", r, font, KANJI));
                from.push(i);
            }
        }
        Some((TextObject { runs, ..t.clone() }, from))
    }

    /// Characters `text` of run `r` (set in composite font `font`), all of class or set `class`,
    /// as a run set in that class's or set's part.
    fn composite_run(&self, text: &str, r: &TextRun, font: &CompositeFont, class: CompositeClass) -> TextRun {
        let p = font.part(class).unwrap_or(&font.parts.kanji);
        let mut st = r.style.clone();
        let base = st.size;
        let (family, style) = self.part_font(font, class);
        st.font_family = family;
        st.font_style = style;
        st.font_version = None;
        st.font_axes.clear();
        st.size = base * p.size / 100.0;
        st.baseline_shift += base * p.baseline / 100.0;
        st.h_scale *= p.h_scale / 100.0;
        st.v_scale *= p.v_scale / 100.0;
        if class == CompositeClass::Fixed(CharClass::Kana) && p.scale_at_center && p.v_scale != 100.0 {
            let centre = self.style_face(&st).map_or(0.38, |f| f.ideographic_centre());
            st.baseline_shift += st.size * centre * (1.0 - p.v_scale / 100.0);
        }
        TextRun { text: text.to_string(), style: st, inline: None }
    }
}

/// The composite fonts [`FontDb::lend_composite_fonts`] made available on its thread, until it
/// drops. It is neither `Send` nor `Sync`: the loan belongs to the thread that made it.
#[must_use = "the fonts are given back when the guard drops"]
pub struct LentCompositeFonts<'a> {
    /// The loan's number, when it lends any font.
    number: Option<u64>,
    thread: PhantomData<(&'a FontDb, *const ())>,
}

impl LentCompositeFonts<'_> {
    /// Lend what `loan` lends, on this thread.
    fn again(loan: &Loan) -> Self {
        let number = NEXT_LOAN.fetch_add(1, Ordering::Relaxed);
        let pushed = LENT.try_with(|l| l.borrow_mut().push(Loan { number, ..loan.clone() })).is_ok();
        Self { number: pushed.then_some(number), thread: PhantomData }
    }
}

impl Drop for LentCompositeFonts<'_> {
    fn drop(&mut self) {
        let Some(number) = self.number else { return };
        // Fails only while the thread's own storage is being destroyed, which drops the loans.
        let _ = LENT.try_with(|l| {
            let mut l = l.borrow_mut();
            if let Some(at) = l.iter().rposition(|loan| loan.number == number) {
                l.remove(at);
            }
        });
    }
}
