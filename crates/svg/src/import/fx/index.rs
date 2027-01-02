//! The `<filter>` elements of an SVG, found by their ids or by their primitives.
//!
//! usvg gives each further object that uses a filter in units of its box a copy of the filter with an id of its
//! own. The copy has the primitives of the element, with the lengths and the region that they have on that object.
//! Filters with the same elements are kept in the order of a sum of their numbers ([`FilterForm::sum`]), and a
//! copy is compared only with those whose sums are close to its own. A filter that can be a CSS function is first
//! compared with up to [`MAX_COMPARED`] filters that have its element, in document order.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use craft_geom::Rect;
use vectorcraft_effects::svg_filter::{FilterForm, MAX_PRIMITIVES, Units, around_id};

use super::Source;

/// The most filters that a copy is compared with, and the most lists of elements that it is looked for in. It is also
/// the number of filters that [`Candidates::can_be_one`] compares before it reads the others of a [`Group`].
const MAX_COMPARED: usize = 256;

/// The most places of a [`Tree`] that the lookup of one copy visits. [`MAX_COMPARED`] lists of [`MAX_PRIMITIVES`]
/// elements have at most this many.
const MAX_VISITED: usize = MAX_COMPARED * MAX_PRIMITIVES;

/// More than [`MAX_COMPARED`] filters, or lists of elements, can be those of a copy, or its lookup would visit more
/// than [`MAX_VISITED`] places. The source of the copy can't be told.
#[derive(Debug)]
pub(in crate::import) struct TooMany;

/// The items of `found`, or an error when there are more than [`MAX_COMPARED`].
fn limited<T>(found: impl Iterator<Item = T>) -> Result<Vec<T>, TooMany> {
    let found: Vec<T> = found.take(MAX_COMPARED + 1).collect();
    if found.len() > MAX_COMPARED { Err(TooMany) } else { Ok(found) }
}

/// The item of `found` when there is only one.
fn only_one<T>(mut found: impl Iterator<Item = T>) -> Option<T> {
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

/// The `<filter>` elements of an SVG.
#[derive(Default)]
pub(crate) struct Sources {
    by_id: HashMap<String, Arc<Source>>,
    /// An index of the filters by their primitives, made at the first lookup of a copy. It is empty from the start
    /// when all filters are found by their ids alone.
    by_names: OnceLock<Tree>,
    /// The same index for the filters with a record, made at the first lookup among these.
    recorded: OnceLock<Tree>,
}

impl Sources {
    pub(super) fn new(by_id: HashMap<String, Source>) -> Self {
        Self { by_id: by_id.into_iter().map(|(id, source)| (id, Arc::new(source))).collect(), ..Self::default() }
    }

    /// Indexes the filters by their primitives in document order.
    fn by_primitives(sources: impl Iterator<Item = Arc<Source>>) -> Tree {
        let mut in_order: Vec<_> = sources.collect();
        in_order.sort_by_key(|s| s.order);
        Tree::of(in_order)
    }

    /// Filters that only their ids find.
    pub(super) fn by_id_only(by_id: HashMap<String, Source>) -> Self {
        Self { by_names: OnceLock::from(Tree::default()), recorded: OnceLock::from(Tree::default()), ..Self::new(by_id) }
    }

    pub(super) fn get(&self, id: &str) -> Option<&Source> {
        self.by_id.get(id).map(|s| &**s)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.by_id.is_empty()
    }

    pub(super) fn values(&self) -> impl Iterator<Item = &Source> {
        self.by_id.values().map(|s| &**s)
    }

    /// The filters whose elements can read as the primitives of `drawn`, a filter as usvg reads it on an object.
    pub(super) fn candidates<'a, 'd>(&'a self, drawn: &'d FilterForm) -> Result<Candidates<'a, 'd>, TooMany> {
        let tree = self.by_names.get_or_init(|| Self::by_primitives(self.by_id.values().cloned()));
        Self::find(tree, drawn)
    }

    /// The same as [`Self::candidates`], among the filters with a record alone.
    pub(super) fn recorded<'a, 'd>(&'a self, drawn: &'d FilterForm) -> Result<Candidates<'a, 'd>, TooMany> {
        let tree = self.recorded.get_or_init(|| Self::by_primitives(self.by_id.values().filter(|s| s.record.is_some()).cloned()));
        Self::find(tree, drawn)
    }

    /// The filters in `tree` whose elements can read as the primitives of `drawn`.
    fn find<'a, 'd>(tree: &'a Tree, drawn: &'d FilterForm) -> Result<Candidates<'a, 'd>, TooMany> {
        let names = names_read(drawn);
        let groups = tree.find(&names, &drawn.clear, drawn.has_result("result"))?;
        Ok(Candidates { groups, names, drawn })
    }
}

/// Filters by the names of their elements. Filters whose first elements have the same names share a place after
/// these elements, which is a number. Place 0 is the one before the first element.
#[derive(Default)]
struct Tree {
    /// For each place, the places after one more element, by the name of that element.
    places: Vec<HashMap<String, usize>>,
    /// The filters by the place after their last element, and by whether one of their primitives sets
    /// `result="result"`. usvg gives the primitive of a CSS function this result. The names that it makes up for
    /// the primitives of an element that set none are different ones.
    groups: HashMap<(usize, bool), Group>,
}

impl Tree {
    /// The tree of `filters`, which are in document order.
    fn of(filters: Vec<Arc<Source>>) -> Self {
        let mut tree = Self { places: vec![HashMap::new()], groups: HashMap::new() };
        for source in filters {
            let mut at = 0;
            for name in &source.primitives {
                let new = tree.places.len();
                at = *tree.places[at].entry(name.clone()).or_insert(new);
                if at == new {
                    tree.places.push(HashMap::new());
                }
            }
            tree.groups.entry((at, source.names_result)).or_default().filters.push(source);
        }
        tree
    }

    /// The filters whose elements can read as `names`, where `result` tells whether a primitive has the result
    /// `result`. An element that reads as a `clear` flood, which paints nothing, can have any name, because usvg
    /// reads every primitive without an area as such a flood. A list whose first elements alone can read as those of
    /// `names` counts for [`MAX_VISITED`] and not for [`MAX_COMPARED`].
    fn find(&self, names: &[String], clear: &[bool], result: bool) -> Result<Vec<&Group>, TooMany> {
        let mut places: Vec<usize> = vec![0];
        let mut remaining = MAX_VISITED;
        for (name, &any) in names.iter().zip(clear) {
            let here = places.iter().filter_map(|&at| self.places.get(at));
            places = if any {
                here.flat_map(|next| next.values().copied()).take(remaining + 1).collect()
            } else {
                here.filter_map(|next| next.get(name).copied()).take(remaining + 1).collect()
            };
            remaining = remaining.checked_sub(places.len()).ok_or(TooMany)?;
            if places.is_empty() {
                break;
            }
        }
        limited(places.into_iter().filter_map(|at| self.groups.get(&(at, result))))
    }
}

/// Filters with the same elements ([`Tree::groups`]).
#[derive(Default)]
struct Group {
    /// In document order.
    filters: Vec<Arc<Source>>,
    forms: OnceLock<Forms>,
}

impl Group {
    /// The filters as usvg reads them. They are read when they are first asked for.
    fn forms(&self) -> &Forms {
        self.forms.get_or_init(|| Forms::of(&self.filters))
    }
}

/// The filters of a [`Group`] as usvg reads them.
#[derive(Default)]
struct Forms {
    /// By the looks of their primitives and the names of their results ([`FilterForm::kind`]).
    by_kind: HashMap<Vec<String>, Lists>,
    /// The filter by the elements that its primitives read as, and `None` for elements that several filters read as.
    /// A filter that usvg can't read by itself is under its own elements.
    only: HashMap<Vec<String>, Option<Arc<Source>>>,
    /// Those that the document's styles can change ([`Source::styled`]), by their regions and subregions.
    styled: Sorted,
    /// Whether usvg can't read one of these by itself.
    styled_unread: bool,
}

impl Forms {
    /// The forms of `filters`, which are in document order.
    fn of(filters: &[Arc<Source>]) -> Self {
        let mut forms = Self::default();
        let mut texts: HashMap<(&str, &str), usize> = HashMap::new();
        let mut by_reading: HashMap<String, Alike> = HashMap::new();
        for source in filters {
            let form = source.form();
            let names = form.map_or_else(|| source.primitives.clone(), names_read);
            forms.only.entry(names).and_modify(|only| *only = None).or_insert_with(|| Some(source.clone()));
            let Some(form) = form else {
                forms.styled_unread |= source.styled;
                continue;
            };
            let text = around_id(&source.xml).map(|around| *texts.entry(around).or_insert(source.order));
            let reading = format!("{:?}", (form, source.units(), source.viewport_subregions, source.has_subregions, source.styled, &source.record));
            let alike = by_reading.entry(reading).or_insert_with(|| Alike { source: source.clone(), text });
            if alike.text != text {
                alike.text = None;
            }
        }
        for alike in by_reading.into_values() {
            let Some(form) = alike.source.form() else { continue };
            let units = alike.source.units();
            if alike.source.styled {
                forms.styled.add(Units { box_lengths: None, ..units }, form, &alike);
            }
            let lists = forms.by_kind.entry(form.kind()).or_default();
            lists.by_lengths.add(Units { box_region: None, subregions: false, ..units }, form, &alike);
            lists.by_numbers.add(units, form, &alike);
        }
        forms.styled.sort();
        for lists in forms.by_kind.values_mut() {
            lists.by_lengths.sort();
            lists.by_numbers.sort();
        }
        forms
    }
}

/// Filters of one [`FilterForm::kind`], in two orders.
#[derive(Default)]
struct Lists {
    /// By the lengths of their primitives.
    by_lengths: Sorted,
    /// By all the numbers that their elements tell: the lengths, the region and the subregions.
    by_numbers: Sorted,
}

/// Filters by the units of their numbers. Each list is in the order of the sum of these numbers, and filters with the
/// same sum are in document order.
#[derive(Default)]
struct Sorted(HashMap<Units, Vec<(f64, Alike)>>);

impl Sorted {
    fn add(&mut self, units: Units, form: &FilterForm, alike: &Alike) {
        self.0.entry(units).or_default().push((form.sum(units), alike.clone()));
    }

    fn sort(&mut self) {
        for list in self.0.values_mut() {
            list.sort_by(|(a, one), (b, other)| a.total_cmp(b).then(one.source.order.cmp(&other.source.order)));
        }
    }

    /// The part of each list that `drawn`, a filter on an object with the box `object`, can be in by the sum of its
    /// numbers.
    fn close<'a>(&'a self, drawn: &FilterForm, object: Rect) -> impl Iterator<Item = &'a [(f64, Alike)]> {
        self.0.iter().map(move |(units, list)| {
            let sums = drawn.sums_of(*units, object);
            let from = list.partition_point(|(sum, _)| sum.total_cmp(sums.start()).is_lt());
            let to = list.partition_point(|(sum, _)| sum.total_cmp(sums.end()).is_le());
            list.get(from..to).unwrap_or_default()
        })
    }
}

/// Filters that read the same and have the same record.
#[derive(Clone)]
pub(super) struct Alike {
    /// The first of them in document order.
    pub(super) source: Arc<Source>,
    /// A number that filters share when their XML is the same apart from the id. `None` when the XML of these filters
    /// differs or is too long to compare.
    pub(super) text: Option<usize>,
}

/// The filters that a copy is looked for among ([`Sources::candidates`] or [`Sources::recorded`]).
pub(super) struct Candidates<'a, 'd> {
    groups: Vec<&'a Group>,
    /// The elements that the primitives of the copy read as.
    names: Vec<String>,
    /// The copy as usvg reads it on its object.
    drawn: &'d FilterForm,
}

impl<'a> Candidates<'a, '_> {
    /// The filter when there is only one.
    pub(super) fn single(&self) -> Option<&'a Source> {
        only_one(self.groups.iter().flat_map(|group| &group.filters)).map(|source| &**source)
    }

    /// The filters whose primitives read as those of the copy, which is on an object with the box `object`. When the
    /// regions, subregions and color spaces of some can be those of the copy, only these.
    pub(super) fn alike(&self, object: Rect) -> Result<Vec<&'a Alike>, TooMany> {
        let near = self.near(object)?;
        if !near.is_empty() {
            return Ok(near);
        }
        let mut alike = self.close(|lists| &lists.by_lengths, object)?;
        alike.retain(|a| a.source.reads_as(self.drawn, object));
        Ok(alike)
    }

    /// Those of [`Self::alike`] whose regions, subregions and color spaces can be those of the copy.
    pub(super) fn near(&self, object: Rect) -> Result<Vec<&'a Alike>, TooMany> {
        // On a small object far from the origin, rounding can make many regions close to each other.
        let mut near = self.close(|lists| &lists.by_numbers, object).or_else(|_| self.close(|lists| &lists.by_lengths, object))?;
        near.retain(|a| a.source.may_cover(self.drawn, object) && a.source.reads_as(self.drawn, object));
        Ok(near)
    }

    /// The filters of the kind of the copy that are close to it in the lists that `sorted` picks.
    fn close(&self, sorted: impl Fn(&'a Lists) -> &'a Sorted, object: Rect) -> Result<Vec<&'a Alike>, TooMany> {
        let kind = self.drawn.kind();
        let of_kind = self.groups.iter().filter_map(|group| group.forms().by_kind.get(&kind));
        limited(of_kind.flat_map(|lists| sorted(lists).close(self.drawn, object)).flatten().map(|(_, alike)| alike))
    }

    /// The only filter whose primitives read as the elements of the copy.
    pub(super) fn only_named(&self) -> Option<&'a Source> {
        only_one(self.groups.iter().filter_map(|group| group.forms().only.get(&self.names)))?.as_deref()
    }

    /// Can the copy, on an object with the box `object`, be one of these filters? For one that the document's styles
    /// can change, only the region and the subregions count. An error when more than [`MAX_COMPARED`] are close to the
    /// copy and none of those that were compared can be its source.
    pub(super) fn can_be_one(&self, object: Rect) -> Result<bool, TooMany> {
        // The filters after the first one that fits are not read.
        let fits = |s: &Arc<Source>| s.may_cover(self.drawn, object) && (s.styled || s.reads_as(self.drawn, object));
        if self.groups.iter().flat_map(|group| group.filters.iter().take(MAX_COMPARED)).any(fits) {
            return Ok(true);
        }
        let mut past_limit = false;
        let mut holds_it = |part: &[(f64, Alike)]| {
            past_limit |= part.len() > MAX_COMPARED;
            part.iter().take(MAX_COMPARED).any(|(_, a)| a.source.may_cover(self.drawn, object))
        };
        let mut forms = self.groups.iter().map(|group| group.forms());
        if forms.any(|read| read.styled_unread || read.styled.close(self.drawn, object).any(&mut holds_it)) || !self.near(object)?.is_empty() {
            return Ok(true);
        }
        if past_limit { Err(TooMany) } else { Ok(false) }
    }
}

/// The names of the elements that the primitives of `form` read as.
fn names_read(form: &FilterForm) -> Vec<String> {
    let element = |look: &str| format!("fe{}", look.split(|c: char| !c.is_ascii_alphanumeric()).next().unwrap_or_default());
    form.primitives.iter().map(|p| element(&p.look)).collect()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::super::{COMPARED, FilterMetadata, READ, Source};
    use super::{MAX_COMPARED, MAX_PRIMITIVES, Sources, Tree};
    use vectorcraft_doc::{Document, Effect, NodeKind};
    use vectorcraft_effects::svg_filter::filter_form;

    /// The document of an SVG with `body`, and the warnings of its import.
    fn read(body: &str) -> (Document, Vec<String>) {
        let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="400">{body}</svg>"#);
        crate::import::import(&svg, &Default::default(), crate::MAX_NODES).unwrap()
    }

    /// The effects of the objects in an SVG with `body` in document order, the warnings of its import, and how many
    /// times a filter was compared with one that usvg read on an object.
    fn opened(body: &str) -> (Vec<Effect>, Vec<String>, usize) {
        COMPARED.set(0);
        let (doc, warnings) = read(body);
        let mut effects = vec![];
        doc.walk(|n| effects.extend(n.appearance.effects.iter().cloned()));
        (effects, warnings, COMPARED.get())
    }

    /// The text that each of `effects` has for the parameter `key`.
    fn params<'a>(effects: &'a [Effect], key: &str) -> Vec<&'a str> {
        effects.iter().map(|e| e.params[key].as_str().unwrap()).collect()
    }

    /// Squares of two sizes that use filter `f{i}`. The second one gets a copy of a filter in units of its box.
    fn squares(i: usize) -> String {
        let (x, y) = (i % 20 * 20, i / 20 * 20);
        [8, 12].map(|side| format!(r##"<rect x="{x}" y="{y}" width="{side}" height="{side}" filter="url(#f{i})"/>"##)).concat()
    }

    /// The effects of `count` filters that `filter` writes, each on its [`squares`], and how many times filters were
    /// compared.
    fn on_squares(count: usize, filter: impl Fn(usize) -> String) -> (Vec<Effect>, usize) {
        let body: String = (0..count).map(|i| filter(i) + &squares(i)).collect();
        let (effects, warnings, compared) = opened(&body);
        assert!(warnings.is_empty(), "{warnings:?}");
        (effects, compared)
    }

    /// Nine elements that each are an `<feOffset>` or an `<feTile>`. Every `i` below 512 gives another list.
    fn elements(i: usize) -> String {
        (0..9).map(|bit| if (i >> bit) & 1 == 0 { "<feOffset/>" } else { "<feTile/>" }).collect()
    }

    /// A lookup by id sorts no filters. The first lookup of a copy sorts all of them, and the first one among the
    /// filters with a record sorts these and finds the same filter as its id.
    #[test]
    fn filters_are_sorted_only_when_a_copy_is_looked_up() {
        let source = |order, record| Source { order, record, primitives: vec!["feOffset".to_string()], ..Source::default() };
        let record = FilterMetadata { blend: Some("multiply".to_string()), glow_gain: None, from_outline: false };
        let sources = Sources::new([("plain".to_string(), source(0, None)), ("recorded".to_string(), source(1, Some(record)))].into());
        let drawn = filter_form(r#"<filter id="copy"><feOffset/></filter>"#).unwrap();
        let initialized = || (sources.by_names.get().is_some(), sources.recorded.get().is_some());

        assert_eq!(initialized(), (false, false));
        let by_id = sources.get("recorded").unwrap();
        assert_eq!(initialized(), (false, false));
        assert!(sources.candidates(&drawn).unwrap().single().is_none());
        assert_eq!(initialized(), (true, false));
        let recorded = sources.recorded(&drawn).unwrap().single().unwrap();
        assert_eq!(initialized(), (true, true));
        assert!(std::ptr::eq(recorded, by_id));
    }

    /// Twice as many filters and objects take about twice as many comparisons, and each object keeps its own filter.
    #[test]
    fn a_copy_is_found_among_many_filters_without_comparing_it_with_all() {
        let number = |i: usize| (i + 1) as f64 * if i % 2 == 0 { 0.01 } else { -0.01 };
        for written in [
            r#"<filter id="ID"><feOffset in="SourceGraphic" dx="NUMBER"/></filter>"#,
            r#"<filter id="ID" primitiveUnits="objectBoundingBox"><feOffset in="SourceGraphic" dx="NUMBER"/></filter>"#,
            r#"<filter id="ID"><feFlood flood-opacity="0"/><feOffset in="SourceGraphic" dx="NUMBER"/></filter>"#,
            r#"<filter id="ID" x="NUMBER"><feTurbulence baseFrequency="0.05"/></filter>"#,
        ] {
            let filter = |i: usize| written.replace("ID", &format!("f{i}")).replace("NUMBER", &number(i).to_string());
            let [few, many] = [40, 80].map(|count| {
                let (effects, compared) = on_squares(count, filter);
                let own: Vec<_> = (0..count).flat_map(|i| [format!("f{i}"), format!("f{i}")]).collect();
                assert_eq!(params(&effects, "name"), own, "{written}");
                compared
            });
            assert!(few > 0 && many <= 3 * few, "{written}: {few}, {many}");
        }
    }

    /// The blend mode that export recorded on one of many filters counts for its copy too.
    #[test]
    fn a_copy_has_the_record_of_its_own_one_of_many_filters() {
        let mode = |i: usize| ["multiply", "screen", "overlay"][i % 3];
        let filter = |i: usize| {
            let by = (i + 1) as f64 * 0.01;
            format!(
                r#"<filter id="f{i}" data-vc-blend="{}" x="-1" y="-1" width="3" height="3" primitiveUnits="objectBoundingBox"><feDropShadow dx="{by}" dy="0" stdDeviation="0.05"/></filter>"#,
                mode(i)
            )
        };
        let [few, many] = [40, 80].map(|count| {
            let (effects, compared) = on_squares(count, filter);
            let own: Vec<_> = (0..count).flat_map(|i| [mode(i), mode(i)]).collect();
            assert_eq!(params(&effects, "mode"), own);
            compared
        });
        assert!(few > 0 && many <= 3 * few, "{few}, {many}");
    }

    /// An `<feFuncR>` is a part of an `<feComponentTransfer>`. usvg skips one that is a child of the filter itself.
    #[test]
    fn a_copy_of_a_filter_with_a_child_that_usvg_skips_is_found() {
        for (written, key, value) in [
            (r#"<filter id="f0"><feFuncR type="identity"/><feOffset in="SourceGraphic" dx="3"/></filter>"#, "name", "f0"),
            (
                r#"<filter id="f0" data-vc-blend="multiply" x="-1" y="-1" width="3" height="3"><feFuncR type="identity"/><feDropShadow dx="2" dy="0" stdDeviation="1"/></filter>"#,
                "mode",
                "multiply",
            ),
        ] {
            let (effects, _) = on_squares(1, |_| written.to_string());
            assert_eq!(params(&effects, key), [value, value], "{written}");
        }
    }

    /// usvg also reads attributes in the SVG, XLink and XML namespaces by their local names.
    #[test]
    fn a_copy_of_a_filter_with_a_prefixed_result_is_found() {
        let namespaces = r#"xmlns:s="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink""#;
        for prefix in ["s", "xlink", "xml"] {
            let filter = format!(r#"<filter id="f0" {namespaces}><feOffset in="SourceGraphic" {prefix}:result="result" dx="3"/></filter>"#);
            let (effects, _) = on_squares(1, |_| filter.clone());
            assert_eq!(params(&effects, "name"), ["f0", "f0"], "{prefix}");
        }
    }

    /// The regions of these shadows depend on the viewport, so the copy is close to all of them. When they are too
    /// many to compare, the blend mode that export recorded on its own one can't be told.
    #[test]
    fn a_recorded_blend_mode_that_can_not_be_told_gives_a_warning() {
        for (count, mode, losses) in [(MAX_COMPARED, "multiply", 0), (MAX_COMPARED + 1, "normal", 1)] {
            let filter = |i: usize| {
                let left = i + 1;
                format!(
                    r#"<filter id="f{i}" data-vc-blend="multiply" filterUnits="userSpaceOnUse" x="-{left}%" y="-100%" width="300%" height="300%" primitiveUnits="objectBoundingBox"><feDropShadow dx="0.2" dy="0" stdDeviation="0.05"/></filter>"#
                )
            };
            let filters: String = (0..count).map(filter).collect();
            let (effects, warnings, _) = opened(&(filters + &squares(0)));
            assert_eq!(params(&effects, "mode"), ["multiply", mode], "{count}");
            let approximated = warnings.iter().filter(|w| w.contains("approximated")).count();
            assert_eq!((warnings.len(), approximated), (losses, losses), "{count}: {warnings:?}");
        }
    }

    /// Too many of these shadows are close to the copy. Its blend mode is unknown only when the filter with the record is
    /// close to it too, as in the last row.
    #[test]
    fn a_record_on_another_filter_does_not_make_a_copy_approximate() {
        let units = r#"filterUnits="userSpaceOnUse" primitiveUnits="objectBoundingBox""#;
        let viewport_region = |left| format!(r#"x="-{left}%" y="-100%" width="300%" height="300%""#);
        let shadow = r#"<feDropShadow dx="0.2" dy="0" stdDeviation="0.05"/>"#;
        let filters: String =
            (0..=MAX_COMPARED).map(|i| format!(r#"<filter id="f{i}" {units} {}>{shadow}</filter>"#, viewport_region(i + 1))).collect();
        let percent = viewport_region(1);
        let user = r#"x="-50" y="-50" width="100" height="100""#;
        let art = squares(0);
        for (primitive, region, losses) in [(r#"<feOffset dx="0.2"/>"#, percent.as_str(), 0), (shadow, user, 0), (shadow, percent.as_str(), 1)] {
            let body = format!(r#"<filter id="recorded" data-vc-blend="multiply" {units} {region}>{primitive}</filter>{filters}{art}"#);
            let (effects, warnings, _) = opened(&body);
            assert_eq!(params(&effects, "mode"), ["normal", "normal"], "{primitive} {region}");
            let approximated = warnings.iter().filter(|w| w.contains("approximated")).count();
            assert_eq!((warnings.len(), approximated), (losses, losses), "{primitive} {region}: {warnings:?}");
        }
    }

    #[test]
    fn filters_that_differ_only_in_their_regions_are_told_apart() {
        let filter = |i: usize| {
            let left = 0.1 + i as f64 * 0.001;
            format!(r#"<filter id="f{i}" x="-{left}"><feOffset in="SourceGraphic" dx="3"/></filter>"#)
        };
        let used = [0, MAX_COMPARED / 2, MAX_COMPARED];
        let filters: String = (0..=MAX_COMPARED).map(filter).collect();
        let (effects, warnings, compared) = opened(&(filters + &used.map(squares).concat()));
        assert!(warnings.is_empty(), "{warnings:?}");
        let own: Vec<_> = used.iter().flat_map(|i| [format!("f{i}"), format!("f{i}")]).collect();
        assert_eq!(params(&effects, "name"), own);
        assert!(compared < MAX_COMPARED, "{compared}");
    }

    /// The object is small for its distance from the origin, so the rounding of its region is larger than the
    /// differences between the offsets of these filters. The offsets, which are in user units, still tell the filters
    /// apart.
    #[test]
    fn a_small_object_far_from_the_origin_has_its_own_one_of_many_filters() {
        let filter = |i: usize| format!(r#"<filter id="f{i}"><feOffset in="SourceGraphic" dx="{}"/></filter>"#, (i + 1) as f64 * 0.0001);
        let filters: String = (0..=MAX_COMPARED).map(filter).collect();
        let own = format!("f{}", MAX_COMPARED / 2);
        let small = format!(r##"<rect x="10000" width="0.5" height="0.5" filter="url(#{own})"/>"##);
        let (effects, warnings, compared) = opened(&(filters + &small.repeat(2)));
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(params(&effects, "name"), [own.as_str(), own.as_str()]);
        assert!(compared < MAX_COMPARED, "{compared}");
    }

    /// Filters that read the same count once, also when their text differs. The first one in the document is the
    /// source of the copy.
    #[test]
    fn filters_that_read_the_same_are_compared_once() {
        for numbered in [false, true] {
            let note = |i: usize| if numbered { format!("<!-- {i} -->") } else { String::new() };
            let filter = |i: usize| format!(r#"<filter id="f{i}">{}<feOffset in="SourceGraphic" dx="3"/></filter>"#, note(i));
            let filters: String = (0..=MAX_COMPARED).map(filter).collect();
            let (effects, warnings, compared) = opened(&(filters + &squares(MAX_COMPARED)));
            assert!(warnings.is_empty(), "{warnings:?}");
            assert_eq!(params(&effects, "name"), [format!("f{MAX_COMPARED}"), "f0".to_string()], "{numbered}");
            assert!(compared < MAX_COMPARED, "{numbered}: {compared}");
        }
    }

    /// The regions of these filters depend on the viewport, so only the offset, which is the same in all, is compared.
    #[test]
    fn a_copy_that_is_close_to_too_many_filters_has_no_source() {
        for (count, compares) in [(MAX_COMPARED, true), (MAX_COMPARED + 1, false)] {
            let filter = |i: usize| {
                let left = i + 1;
                format!(
                    r#"<filter id="f{i}" filterUnits="userSpaceOnUse" x="-{left}%" y="0" width="200%" height="200%" primitiveUnits="objectBoundingBox"><feOffset in="SourceGraphic" dx="0.5"/></filter>"#
                )
            };
            let filters: String = (0..count).map(filter).collect();
            let (effects, warnings, compared) = opened(&(filters + &squares(0)));
            assert_eq!(params(&effects, "name"), ["f0"], "{count}");
            assert!(matches!(warnings.as_slice(), [w] if w.contains("isn't supported")), "{count}: {warnings:?}");
            assert_eq!(compared > 0, compares, "{count}: {compared}");
        }
    }

    /// usvg reads a primitive without an area as a flood that paints nothing. It reads an `<feTile>` as such a flood
    /// too when the tile lies outside the region of the filter on the object.
    #[test]
    fn a_copy_with_a_clear_primitive_is_found_among_many_lists_of_elements() {
        let others: String = (0..=MAX_COMPARED).map(|i| format!(r#"<filter id="other{i}"><feOffset/>{}</filter>"#, elements(i))).collect();
        let last = format!(r#"<filter id="f3"><feFlood flood-opacity="0"/>{}</filter>"#, elements(MAX_COMPARED));
        let used: String = [
            r#"<filter id="f0" primitiveUnits="objectBoundingBox"><feTile width="0" height="1"/><feOffset in="SourceGraphic" dx="0.1"/></filter>"#,
            r#"<filter id="f1" primitiveUnits="objectBoundingBox"><feFlood flood-opacity="0"/><feOffset in="SourceGraphic" dx="0.2"/></filter>"#,
            r##"<filter id="f2"><feFlood flood-color="#ff0000" x="0" y="0" width="10" height="10" result="tile"/><feTile in="tile"/><feOffset in="SourceGraphic" dx="3"/></filter>"##,
            &last,
        ]
        .into_iter()
        .enumerate()
        .map(|(i, filter)| filter.to_string() + &squares(i))
        .collect();
        let (effects, warnings, _) = opened(&(others + &used));
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(params(&effects, "name"), ["f0", "f0", "f1", "f1", "f2", "f2", "f3", "f3"]);
    }

    /// Each of the nine floods of this filter paints nothing, so its copy can have any of these lists of elements.
    #[test]
    fn a_copy_that_can_have_too_many_lists_of_elements_has_no_source() {
        let moved = r#"<feOffset in="SourceGraphic" dx="3"/>"#;
        let own = format!(r#"<filter id="f0">{}{moved}</filter>{}"#, r#"<feFlood flood-opacity="0"/>"#.repeat(9), squares(0));
        for (count, names, losses) in [(MAX_COMPARED - 1, &["f0", "f0"][..], 0), (MAX_COMPARED, &["f0"][..], 1)] {
            let others: String = (0..count).map(|i| format!(r#"<filter id="other{i}">{}{moved}</filter>"#, elements(i))).collect();
            let (effects, warnings, _) = opened(&(others + &own));
            assert_eq!(params(&effects, "name"), names, "{count}");
            let left_out = warnings.iter().filter(|w| w.contains("isn't supported")).count();
            assert_eq!((warnings.len(), left_out), (losses, losses), "{count}: {warnings:?}");
        }
    }

    /// The first nine elements of each other filter can be those of this filter, and the last one is another element.
    #[test]
    fn a_copy_is_found_among_many_lists_that_only_begin_like_its_own() {
        let others: String = (0..=MAX_COMPARED).map(|i| format!(r#"<filter id="other{i}">{}<feBlend/></filter>"#, elements(i))).collect();
        let clear = r#"<feFlood flood-opacity="0"/>"#.repeat(9);
        let own = format!(r#"<filter id="f0">{clear}<feOffset in="SourceGraphic" dx="3"/></filter>{}"#, squares(0));
        let (effects, warnings, _) = opened(&(others + &own));
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(params(&effects, "name"), ["f0", "f0"]);
    }

    /// The lists have as many places as one lookup visits. Another list with one element adds one more place.
    #[test]
    fn a_lookup_stops_when_it_would_visit_too_many_places() {
        let source = |primitives: Vec<String>| Arc::new(Source { primitives, ..Source::default() });
        let names = vec!["feOffset".to_string(); MAX_PRIMITIVES];
        let clear = vec![true; MAX_PRIMITIVES];
        let list = |i: usize| {
            let mut primitives = names.clone();
            primitives[0] = format!("fe{i}");
            source(primitives)
        };
        let mut sources: Vec<_> = (0..MAX_COMPARED).map(list).collect();
        assert_eq!(Tree::of(sources.clone()).find(&names, &clear, false).unwrap().len(), MAX_COMPARED);
        sources.push(source(vec!["feTile".to_string()]));
        assert!(Tree::of(sources).find(&names, &clear, false).is_err());
    }

    /// The tile lies inside the region of the filter on these objects, so usvg reads the `<feTile>` as one. The filter
    /// is found beside one with a flood in that place.
    #[test]
    fn a_tile_that_paints_on_the_object_is_told_from_a_flood() {
        let floods = r#"<filter id="floods"><feFlood/><feFlood/><feFlood/></filter>"#;
        let tiled = r##"<filter id="f10"><feFlood flood-opacity="0"/><feFlood flood-color="#ff0000" x="200" y="0" width="10" height="10" result="tile"/><feTile in="tile"/></filter>"##;
        let (effects, warnings, _) = opened(&format!("{floods}{tiled}{}", squares(10)));
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(params(&effects, "name"), ["f10", "f10"]);
    }

    /// usvg reads filters by themselves only when a copy can have the elements of several. The other filters here have
    /// other elements or another number of them.
    #[test]
    fn only_filters_with_the_elements_of_a_copy_are_read() {
        let others = r#"<filter id="a"><feFlood/></filter><filter id="b"><feFlood/><feTile/></filter><filter id="c"><feFlood/><feOffset/><feOffset/></filter>"#;
        let filter = |i: usize| {
            let dx = i + 1;
            format!(r#"<filter id="f{i}"><feFlood flood-opacity="0"/><feOffset in="SourceGraphic" dx="{dx}"/></filter>"#)
        };
        for (count, expected) in [(1, 0), (2, 2)] {
            READ.set(0);
            let (effects, _) = on_squares(count, |i| if i == 0 { others.to_string() + &filter(i) } else { filter(i) });
            let own: Vec<_> = (0..count).flat_map(|i| [format!("f{i}"), format!("f{i}")]).collect();
            assert_eq!(params(&effects, "name"), own);
            assert_eq!(READ.get(), expected, "{count}");
        }
    }

    /// A CSS function in a list is told by its region from filters with its primitive, lengths and color space.
    #[test]
    fn a_css_function_is_told_from_many_filters_with_its_primitive() {
        let blur = |i: usize| {
            let region = format!(r#"x="-{}" y="-0.5" width="2" height="2""#, 0.6 + i as f64 * 0.001);
            format!(r#"<filter id="f{i}" {region} color-interpolation-filters="sRGB"><feGaussianBlur stdDeviation="2" result="result"/></filter>"#)
        };
        let blurs: String = (0..=MAX_COMPARED).map(blur).collect();
        let moved = r#"<filter id="moved"><feOffset in="SourceGraphic" dx="3"/></filter>"#;
        let list = r##"<rect width="40" height="40" filter="url(#moved) blur(2px)"/>"##;
        let (effects, warnings, compared) = opened(&format!("{blurs}{moved}{list}"));
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(effects.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["svg.filter", "blur.gaussian"]);
        assert!(compared < MAX_COMPARED, "{compared}");
    }

    /// The document's styles can change these filters, so only their regions tell them from a CSS function. The
    /// shadow of the function lies outside the region that usvg gives it, and is cut off there only when the function
    /// can be one of the filters. Import reads the filters after the first one with that region only when it is not
    /// among the first [`MAX_COMPARED`].
    #[test]
    fn many_styled_filters_with_other_regions_do_not_cut_a_css_function() {
        let styled = |i: usize, region: &str| {
            format!(r#"<filter id="f{i}" class="dark" {region}><feDropShadow dx="{i}" dy="5" stdDeviation="2" result="result"/></filter>"#)
        };
        let many = MAX_COMPARED + 1;
        let others: String = (0..many).map(|i| styled(i, &format!(r#"x="-{}""#, 0.6 + i as f64 * 0.001))).collect();
        let same_region = |count: usize| (many..many + count).map(|i| styled(i, r#"x="-0.5" y="-0.5" width="2" height="2""#)).collect::<String>();
        for (filters, clips, reads) in
            [(same_region(1), 1, 1), (same_region(many), 1, 1), (others.clone(), 0, many), (others + &same_region(many), 1, 2 * many)]
        {
            READ.set(0);
            let (doc, warnings) = read(&format!(r#"{filters}<rect width="40" height="40" filter="drop-shadow(90px 0 1px #0000ff)"/>"#));
            assert_eq!(READ.get(), reads);
            assert!(warnings.is_empty(), "{warnings:?}");
            let mut found = 0;
            doc.walk(|n| found += usize::from(matches!(n.kind, NodeKind::Group { clip: true, .. })));
            assert_eq!(found, clips);
        }
    }

    /// The regions of these filters have the weighted sum of the region that usvg gives the function, so the function
    /// can't be told from more than [`MAX_COMPARED`] of them. A shadow at 90 pixels lies outside that region, and one
    /// at 5 pixels lies inside. In the last row, the first filter reads as the function and has that region, so the
    /// function is taken for a copy of it and is cut without a warning.
    /// A recorded blend mode on an offset filter does not change which shadows are cut or warned about.
    #[test]
    fn a_css_function_past_the_lookup_limit_warns_when_its_region_cuts_art() {
        for (indices, dx, tail, cuts, losses) in [
            (1..MAX_COMPARED + 1, 90, "", 0, 0),
            (1..MAX_COMPARED + 2, 90, "", 1, 1),
            (1..MAX_COMPARED + 2, 5, "", 0, 0),
            (1..MAX_COMPARED + 2, 90, " blur(1px)", 1, 1),
            (0..MAX_COMPARED + 1, 90, "", 1, 0),
        ] {
            let count = indices.len();
            let filter = |i: usize| {
                let d = i as f64 / 1024.0;
                let region = format!(r#"x="{}" y="-0.5" width="{}" height="{}""#, -0.5 - 2.0 * d, 2.0 + 2.0 * d, 2.0 + d);
                let shadow = format!(r##"<feDropShadow dx="{dx}" dy="0" stdDeviation="1" flood-color="#0000ff" result="result"/>"##);
                format!(r#"<filter id="f{i}" {region} color-interpolation-filters="sRGB">{shadow}</filter>"#)
            };
            let filters: String = indices.map(filter).collect();
            let body = format!(r#"{filters}<rect width="40" height="40" filter="drop-shadow({dx}px 0 1px #0000ff){tail}"/>"#);
            for recorded in ["", r#"<filter id="recorded" data-vc-blend="multiply"><feOffset dx="1"/></filter>"#] {
                let (doc, warnings) = read(&format!("{recorded}{body}"));
                let mut clips = 0;
                doc.walk(|n| clips += usize::from(matches!(n.kind, NodeKind::Group { clip: true, .. })));
                let approximated = warnings.iter().filter(|w| w.contains("approximated")).count();
                assert_eq!((clips, approximated, warnings.len()), (cuts, losses, losses), "{count} {dx}{tail} {recorded}: {warnings:?}");
            }
        }
    }

    /// No effect draws these functions. The filter beside each one has its region, its color space and its kind of
    /// primitive, with other values.
    #[test]
    fn a_css_function_is_not_taken_for_a_filter_that_reads_differently() {
        for (function, primitive) in [
            ("grayscale(1)", r#"<feColorMatrix type="saturate" values="0"/>"#),
            ("grayscale(1)", r#"<feColorMatrix type="saturate" values="0" result="result"/>"#),
            ("brightness(0.5)", r#"<feComponentTransfer result="result"><feFuncR type="linear" slope="0.5"/></feComponentTransfer>"#),
        ] {
            let filter = format!(r#"<filter id="f0" color-interpolation-filters="sRGB">{primitive}</filter>"#);
            let (effects, warnings, _) = opened(&format!(r#"{filter}<rect width="40" height="40" filter="{function}"/>"#));
            assert!(effects.is_empty(), "{function} {primitive}: {effects:?}");
            assert!(matches!(warnings.as_slice(), [w] if w.contains("isn't supported")), "{function} {primitive}: {warnings:?}");
            // The filter itself is found for the object that gets a copy of it.
            let (effects, _) = on_squares(1, |_| filter.clone());
            assert_eq!(params(&effects, "name"), ["f0", "f0"], "{primitive}");
        }
    }
}
