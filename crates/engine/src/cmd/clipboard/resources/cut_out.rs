//! A document that holds some objects of another one, with only the resources those objects use.

use std::cell::OnceCell;
use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use serde_json::{Map, Value, json};
use vectorcraft_addons::packaging::roles::{ROLES_KEY, Role};
use vectorcraft_brush::{Brush, BrushKind};
use vectorcraft_color::{Paint, Swatch};
use vectorcraft_doc::swatches::walk_with_masks;
use vectorcraft_doc::{
    ChangedMasks, DEFAULT_GRAPHIC_STYLE, Document, KinsokuSet, Node, NodeId, NodeKind, ParaStyle, SYMBOL_EXPORT_TYPE, SYMBOL_NINE_SLICE,
    SYMBOL_PIXEL_ALIGNED, SYMBOL_REGISTRATION, SYMBOL_SIZES, SYMBOL_VARIANTS, VariantBases, name_template_sources_in_with,
    name_template_sources_with,
};
use vectorcraft_tools::distort::perspective;

use super::super::super::textstyles::{NORMAL_CHAR, NORMAL_PARA};
use super::{Brushes, Defs, Ref, Res, Source, Used, appearance_filter_names, node_filter_names};

/// A copy of `doc` for a file or the clipboard, with `layers`, which hold some of its objects, in
/// place of its own, with the threads of the frames they hold ([`crate::cmd::threads::keep_held_frames`])
/// and with only the resources those objects use ([`with_used_resources`]). Objects of an opacity mask or a
/// symbol that is being edited are art like any other in the copy ([`Document::keep_edit_layers`]).
pub(in crate::cmd) fn cut_to_layers(doc: &Document, layers: Vec<Arc<Node>>) -> Document {
    let mut d = doc.clone();
    d.layers = layers;
    d.keep_edit_layers();
    crate::cmd::threads::keep_held_frames(&mut d);
    with_used_resources(d)
}

/// `d` with only the resources that the objects on its layers use, including paragraph sets and
/// SVG filters. The saved selections, collected assets, variables and data sets
/// keep what is about those objects. The saved views, the materials and Repeater styles in the
/// document's lists (objects hold copies of theirs), the print and export settings, and the data of
/// plug-ins and other apps are left out. The Default Graphic Style and the Normal text styles stay
/// with the resources they use. The settings that decide how the objects are drawn stay too.
/// A save leaves out the images that nothing in the document shows.
fn with_used_resources(mut d: Document) -> Document {
    let mut held = drop_other_records(&mut d);
    let library = OnceCell::new();
    // An open path in brush art can use a fill that is hidden now.
    let stored = |d: &Document| {
        d.unknown.get(vectorcraft_brush::DOC_KEY).map_or_else(|| vectorcraft_brush::defaults().to_vec(), vectorcraft_brush::parse_library)
    };
    let used = Used::of_document(&Defs { brushes: Brushes::Lazy(&d, &library, stored), ..Defs::of(&d, &library) }, &d);
    let mut brushes: Vec<Brush> = library.into_inner().unwrap_or_default();
    brushes.retain(|b| used.has(Res::Brush, &b.name));

    let bases: VariantBases = d.variant_bases().into_iter().filter(|(name, of)| used.has(Res::Symbol, name) && !used.has(Res::Symbol, of)).collect();
    let stores_brushes = d.unknown.contains_key(vectorcraft_brush::DOC_KEY);
    // A linked image that shows its preview, as while its file is missing, can have a plate of any
    // spot ink.
    let plates_unknown = d.images.iter().any(|(key, blob)| blob.is_proxy() && used.has(Res::Image, key));
    let keeps = |w: &Swatch| used.keeps(w) || plates_unknown && w.spot;
    let swatches: HashSet<String> = d.swatches_iter().filter(|w| keeps(w)).map(|w| w.name.clone()).collect();
    if d.unknown.contains_key(Document::SYMBOL_SET_DENSITY_KEY) {
        hold_stored(&d, &used, &brushes, &mut held);
    }
    d.unknown = used_records(&d.unknown, &used, &brushes, &swatches, &held).into();
    d.symbols.retain(|s| used.has(Res::Symbol, &s.name));
    d.patterns.retain(|p| used.has(Res::Pattern, &p.name));
    d.graph_designs.retain(|g| used.has(Res::GraphDesign, &g.name));
    d.swatches = d.swatches.iter().filter(|w| keeps(w)).cloned().collect::<Vec<_>>().into();
    let mut groups = d.swatch_groups.to_vec();
    groups.iter_mut().for_each(|g| g.swatches.retain(keeps));
    groups.retain(|g| !g.swatches.is_empty());
    d.swatch_groups = groups.into();
    d.graphic_styles = d
        .graphic_styles
        .iter()
        .filter(|g| g.name == DEFAULT_GRAPHIC_STYLE || g.id != 0 && used.styles.contains(&g.id))
        .cloned()
        .collect::<Vec<_>>()
        .into();
    d.char_styles = d.char_styles.iter().filter(|s| used.has(Res::CharStyle, &s.name)).cloned().collect::<Vec<_>>().into();
    d.para_styles = d.para_styles.iter().filter(|s| used.has(Res::ParaStyle, &s.name)).cloned().collect::<Vec<_>>().into();
    d.composite_fonts = d.composite_fonts.iter().filter(|f| used.families.contains(&f.name.to_lowercase())).cloned().collect::<Vec<_>>().into();

    name_after_bases(&mut d, &mut brushes, &bases);
    // Store the used defaults if the document had no library.
    if !stores_brushes {
        vectorcraft_brush::store(&mut d, &brushes);
    }
    keep_named_sets(&mut d, &brushes);
    d
}

impl Used {
    /// Resources used by the objects on the layers of `d`, the Default Graphic Style, the Normal
    /// text styles, and the pattern being edited if its layer stays.
    fn of_document<'a>(defs: &Defs<'a>, d: &'a Document) -> Self {
        let mut used = Self { follow_settings: true, ..Self::default() };
        let mut todo: Vec<Source<'a>> = d.layers.iter().map(|l| Source::Node(l)).collect();
        todo.extend(d.graphic_styles.iter().filter(|g| g.name == DEFAULT_GRAPHIC_STYLE).map(|g| Source::Appearance(&g.appearance)));
        used.note(defs, Ref::Name(Res::CharStyle, NORMAL_CHAR), &mut todo);
        used.note(defs, Ref::Name(Res::ParaStyle, NORMAL_PARA), &mut todo);
        if let Some(edit) = &d.pattern_edit {
            used.note(defs, Ref::Name(Res::Pattern, &edit.pattern), &mut todo);
            // Cancel puts this tile back.
            todo.extend(edit.original.iter().flat_map(|p| &p.art).map(|n| Source::Node(n)));
        }
        used.follow(defs, todo);
        used
    }

    /// Does a document with only the resources used keep swatch `w`: one that is used, the swatch of
    /// a pattern used, or a built-in one?
    fn keeps(&self, w: &Swatch) -> bool {
        let pattern = matches!(&w.paint, Paint::Pattern { pattern, .. } if self.has(Res::Pattern, pattern));
        w.is_reserved() || pattern || self.has(Res::Swatch, &w.name) || self.carries(w)
    }
}

/// Takes out of `d` what its lists and settings say about objects that its layers don't hold, and
/// the lists and settings that decide nothing about how the objects are drawn. Returns the ids of the
/// objects on its layers.
fn drop_other_records(d: &mut Document) -> HashSet<NodeId> {
    let mut held = HashSet::new();
    for l in &d.layers {
        l.walk(&mut |n| {
            held.insert(n.id);
        });
    }
    d.pattern_edit = d.pattern_edit.take().filter(|edit| held.contains(&edit.layer));
    let mut selections = d.saved_selections.to_vec();
    selections.iter_mut().for_each(|s| s.objects.retain(|id| held.contains(id)));
    selections.retain(|s| !s.objects.is_empty());
    d.saved_selections = selections.into();
    d.assets.iter_mut().for_each(|a| a.nodes.retain(|id| held.contains(id)));
    d.assets.retain(|a| !a.nodes.is_empty());

    let variables = &mut *d.variables;
    variables.bindings.retain(|id, _| held.contains(id));
    let bound: BTreeSet<String> = variables.bindings.values().flatten().cloned().collect();
    variables.variables.retain(|v| bound.contains(&v.name));
    variables.datasets.iter_mut().for_each(|set| set.values.retain(|name, _| bound.contains(name)));
    variables.datasets.retain(|set| !set.values.is_empty());
    let active = variables.active_dataset.take();
    variables.active_dataset = active.filter(|name| variables.datasets.iter().any(|set| set.name == *name));

    d.views.clear();
    d.materials = Default::default();
    d.repeater_styles = Default::default();
    d.export_settings.clear();
    d.print_setup = None;
    d.extra.clear();
    held
}

/// Adds to `held` the ids of the objects in the opacity masks on the layers of `d`, and in the art of the
/// symbols, patterns and graph designs `used`, of `brushes`, the brushes used, and of the tile that pattern
/// editing's Cancel puts back.
fn hold_stored(d: &Document, used: &Used, brushes: &[Brush], held: &mut HashSet<NodeId>) {
    let symbols = d.symbols.iter().filter(|s| used.has(Res::Symbol, &s.name)).map(|s| &s.art);
    let designs = d.graph_designs.iter().filter(|g| used.has(Res::GraphDesign, &g.name)).map(|g| &g.art);
    let original = d.pattern_edit.iter().filter_map(|edit| edit.original.as_ref());
    let patterns = d.patterns.iter().filter(|p| used.has(Res::Pattern, &p.name)).chain(original).flat_map(|p| &p.art);
    let art = d.layers.iter().chain(symbols).chain(designs).chain(patterns).map(|art| &**art);
    for art in art.chain(brushes.iter().flat_map(Brush::art)) {
        walk_with_masks(art, &mut |n| {
            held.insert(n.id);
        });
    }
}

/// The entries of `records` ([`Document::unknown`]) for the resources `used`, the perspective grid,
/// and the Symbol Set Densities for the objects in `held`. A symbol variant keeps its link when
/// its base symbol is used too. `brushes` are the brushes used, and `swatches` names the swatches kept.
fn used_records(
    records: &Map<String, Value>,
    used: &Used,
    brushes: &[Brush],
    swatches: &HashSet<String>,
    held: &HashSet<NodeId>,
) -> Map<String, Value> {
    let entries = |value: &Value, keep: &dyn Fn(&str, &Value) -> bool| {
        let kept: Map<String, Value> =
            value.as_object()?.iter().filter(|(name, v)| keep(name, v)).map(|(name, v)| (name.clone(), v.clone())).collect();
        (!kept.is_empty()).then_some(Value::Object(kept))
    };
    let names = |res: Res, v: Option<&Value>| v.and_then(Value::as_str).is_some_and(|name| used.has(res, name));
    let kept = |key: &str, value: &Value| match key {
        SYMBOL_REGISTRATION | SYMBOL_EXPORT_TYPE | SYMBOL_NINE_SLICE | SYMBOL_PIXEL_ALIGNED | SYMBOL_SIZES => {
            entries(value, &|name, _| used.has(Res::Symbol, name))
        }
        SYMBOL_VARIANTS => entries(value, &|name, v| used.has(Res::Symbol, name) && names(Res::Symbol, v.get("of"))),
        vectorcraft_brush::DOC_KEY => {
            // A stroke names a brush as the library does, which numbers a name that repeats.
            let (library, slots) = if brushes.is_empty() { Default::default() } else { vectorcraft_brush::parse_library_with_slots(value) };
            let stored = library.iter().zip(slots).filter(|(b, _)| used.has(Res::Brush, &b.name));
            let entry = |(b, slot): (&Brush, usize)| {
                let mut entry = value.get(slot)?.clone();
                entry.as_object_mut()?.insert("name".into(), json!(b.name));
                Some(entry)
            };
            Some(Value::Array(stored.filter_map(entry).collect()))
        }
        vectorcraft_brush::CURRENT_KEY => names(Res::Brush, Some(value)).then(|| value.clone()),
        vectorcraft_brush::SEED_NAMES => entries(value, &|name, _| used.has(Res::Brush, name)),
        // Dropping the table can give a swatch that stays a role by its default name.
        ROLES_KEY => {
            let stays = |name: &str| used.has(Res::Swatch, name) || swatches.contains(name);
            let named = value.as_object()?.values().filter_map(Value::as_str).any(stays);
            (named || Role::ALL.into_iter().map(Role::name).any(stays)).then(|| value.clone())
        }
        Document::SYMBOL_SET_DENSITY_KEY => entries(value, &|id, _| id.parse::<u64>().is_ok_and(|id| held.contains(&NodeId(id)))),
        perspective::DOC_KEY => Some(value.clone()),
        _ => None,
    };
    records.iter().filter_map(|(key, value)| Some((key.clone(), kept(key, value)?))).collect()
}

/// Names the sources of Template Repeaters that draw the variants in `bases` after their base symbols
/// ([`name_template_sources_with`]), in the art of `d` and of `brushes`: `d` doesn't hold those symbols.
fn name_after_bases(d: &mut Document, brushes: &mut [Brush], bases: &VariantBases) {
    if bases.is_empty() {
        return;
    }
    let base = |name: &str| bases.get(name).map(String::as_str);
    let mut masks = ChangedMasks::default();
    for art in d.art_roots_mut() {
        name_template_sources_in_with(art, &base, &mut masks);
    }
    // The raw entries and the brushes used are in the same library order.
    let mut entries = d.unknown.get_mut(vectorcraft_brush::DOC_KEY).and_then(Value::as_array_mut).into_iter().flatten();
    for brush in brushes {
        let mut entry = entries.next().and_then(Value::as_object_mut);
        let mut name_art = |field: &str, art: &mut Node| {
            let before = art.clone();
            name_template_sources_with(art, &base, &mut masks);
            if *art != before
                && let Some(raw) = entry.as_deref_mut()
            {
                raw.insert(field.into(), vectorcraft_brush::art_json(art.clone()));
            }
        };
        match &mut brush.kind {
            BrushKind::Art(b) => name_art("art", &mut b.art),
            BrushKind::Scatter(b) => name_art("art", &mut b.art),
            BrushKind::Pattern(b) => {
                name_art("side", &mut b.side);
                for (field, art) in
                    [("outer_corner", &mut b.outer_corner), ("inner_corner", &mut b.inner_corner), ("start", &mut b.start), ("end", &mut b.end)]
                {
                    if let Some(art) = art {
                        name_art(field, art);
                    }
                }
            }
            BrushKind::Calligraphic(_) | BrushKind::Bristle(_) => {}
        }
    }
}

/// Keeps the Kinsoku Shori sets, Mojikumi sets and SVG filters of `d` that its art, its styles and
/// the art of `brushes` name.
fn keep_named_sets(d: &mut Document, brushes: &[Brush]) {
    if d.kinsoku_sets.is_empty() && d.mojikumi_sets.is_empty() && d.svg_filters.is_empty() {
        return;
    }
    let mut named = NamedSets::default();
    d.art_roots().for_each(|art| named.note_art(art));
    brushes.iter().flat_map(Brush::art).for_each(|art| named.note_art(art));
    d.graphic_styles.iter().for_each(|g| appearance_filter_names(&g.appearance, &mut named.filters));
    d.para_styles.iter().for_each(|s| named.note_style(&s.attrs));
    d.kinsoku_sets = d
        .kinsoku_sets
        .iter()
        .filter(|set| named.kinsoku.iter().any(|name| KinsokuSet::same_name(name, &set.name)))
        .cloned()
        .collect::<Vec<_>>()
        .into();
    d.mojikumi_sets = d.mojikumi_sets.iter().filter(|set| named.mojikumi.contains(&set.name.to_lowercase())).cloned().collect::<Vec<_>>().into();
    d.svg_filters.retain(|f| named.filters.contains(&f.name));
}

/// The names of the paragraph sets and SVG filters that some art and styles use.
#[derive(Default)]
struct NamedSets {
    kinsoku: BTreeSet<String>,
    /// Lowercased.
    mojikumi: BTreeSet<String>,
    filters: BTreeSet<String>,
}

impl NamedSets {
    fn note_art(&mut self, art: &Node) {
        node_filter_names(art, &mut self.filters);
        walk_with_masks(art, &mut |n| {
            if let NodeKind::Text(t) = &n.kind {
                t.para_styles().for_each(|p| self.note_para(p));
            }
            // The paragraph attributes a graph keeps for its labels.
            if let Some(graph) = n.extras().graph.as_deref() {
                let l = &graph.label_styles;
                [&l.values_para, &l.categories_para, &l.legend_para].into_iter().flatten().for_each(|p| self.note_para(p));
            }
        });
    }

    fn note_para(&mut self, p: &ParaStyle) {
        self.kinsoku.extend(p.kinsoku_set.iter().map(|set| set.name.clone()));
        self.mojikumi.extend(p.mojikumi_set.iter().map(|set| set.name.to_lowercase()));
    }

    /// The sets a paragraph style with attributes `attrs` gives.
    fn note_style(&mut self, attrs: &Map<String, Value>) {
        let name = |key: &str| attrs.get(key)?.get("name")?.as_str();
        self.kinsoku.extend(name("kinsoku_set").map(str::to_string));
        self.mojikumi.extend(name("mojikumi_set").map(str::to_lowercase));
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use craft_geom::{Affine, PathData, Point, SubPath};
    use vectorcraft_color::{Color, SwatchGroup};
    use vectorcraft_doc::pattern::{add_pattern, pattern_paint};
    use vectorcraft_doc::shaper::{FaceEdit, FaceSelector, ShaperSpec};
    use vectorcraft_doc::{
        Appearance, DataSet, DataValue, Effect, ExportAsset, GraphicStyle, ImageBlob, ImageObject, Mojikumi, MojikumiSet, PatternDef, PatternEdit,
        RepeatKind, RepeatSpec, SavedSelection, SavedView, SvgFilter, Symbol, SymbolOverride, SymbolVariant, TextObject, TextStyleDef, Variable,
        VariableKind,
    };

    use super::super::DUOTONE;
    use super::*;

    /// Object `id` filled with `fill`.
    fn filled(id: u64, fill: Paint) -> Node {
        let mut n = Node::group(NodeId(id), vec![]);
        n.appearance = Appearance::basic(fill, Paint::None, 1.0).into();
        n
    }

    fn linked(name: &str) -> Paint {
        Paint::Solid { color: Color::BLACK, swatch: Some(name.into()), tint: 1.0 }
    }

    fn open_path(id: u64, fill: Paint) -> Node {
        let open = SubPath::polyline(&[Point::ZERO, Point::new(10.0, 0.0), Point::new(10.0, 10.0)], false);
        let appearance = Appearance::basic(fill, Paint::solid(Color::BLACK), 1.0);
        Node::path(NodeId(id), PathData::new(vec![open]), appearance)
    }

    fn ink(name: &str) -> Swatch {
        Swatch { name: name.into(), paint: Paint::solid(Color::BLACK), global: true, spot: false }
    }

    fn instance(id: u64, symbol: &str) -> Node {
        Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY })
    }

    fn symbol(name: &str, art: Node) -> Symbol {
        Symbol { name: name.into(), art: Arc::new(art), dynamic: false }
    }

    /// A document with one layer that holds `nodes`, and no swatches, styles or brushes.
    fn doc_of(nodes: Vec<Node>) -> Document {
        let mut d = Document::new(100.0, 100.0);
        let mut layer = Node::layer(NodeId(1), "Layer", vectorcraft_doc::LayerColor::Preset(0));
        *layer.children_mut().unwrap() = nodes.into_iter().map(Arc::new).collect();
        d.layers = vec![Arc::new(layer)];
        d.swatches = vec![].into();
        d.swatch_groups = vec![].into();
        d.graphic_styles = vec![].into();
        vectorcraft_brush::store(&mut d, &[]);
        d
    }

    /// The names of `list`.
    fn names<T>(list: &[T], name: impl Fn(&T) -> &String) -> Vec<&str> {
        list.iter().map(|x| name(x).as_str()).collect()
    }

    /// Symbols, patterns, swatches and brushes stay when the objects lead to them through each other.
    #[test]
    fn resources_used_through_other_resources_stay() {
        let mut brushed = filled(3, Paint::None);
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        look.stroke_mut().unwrap().brush = Some("Leaves".into());
        brushed.appearance = look.into();
        let mut d = doc_of(vec![instance(2, "Card"), brushed]);
        let brush = |name: &str, symbol: &str| {
            let mut b = vectorcraft_brush::defaults().iter().find(|b| !b.art().is_empty()).unwrap().clone();
            b.name = name.into();
            for art in b.art_mut() {
                *art = Node::group(NodeId(20), vec![Arc::new(art.clone()), Arc::new(instance(21, symbol))]);
            }
            b
        };
        vectorcraft_brush::store(&mut d, &[brush("Leaves", "Leaf"), brush("Unused", "Unused leaf")]);
        d.symbols = vec![
            symbol("Card", Node::group(NodeId(10), vec![Arc::new(instance(11, "Dot"))])),
            symbol("Dot", filled(12, pattern_paint("Checks"))),
            symbol("Leaf", filled(13, linked("Green"))),
            symbol("Unused", filled(14, pattern_paint("Unused tile"))),
            symbol("Unused leaf", filled(15, linked("Unused ink"))),
        ];
        add_pattern(&mut d, PatternDef::new("Checks", vec![Arc::new(filled(16, linked("Red")))]));
        add_pattern(&mut d, PatternDef::new("Unused tile", vec![Arc::new(filled(17, linked("Unused ink")))]));
        d.swatches.extend(["Red", "Unused ink"].map(ink));
        d.swatch_groups = [("Leaves", vec!["Green", "Unused ink"]), ("Other", vec!["Unused green"])]
            .map(|(name, inks)| SwatchGroup { name: name.into(), swatches: inks.into_iter().map(ink).collect() })
            .to_vec()
            .into();
        for name in ["Dot", "Unused"] {
            d.set_symbol_pixel_aligned(name, true);
        }

        let d = with_used_resources(d);
        assert_eq!(names(&d.symbols, |s| &s.name), ["Card", "Dot", "Leaf"]);
        assert_eq!(names(&d.patterns, |p| &p.name), ["Checks"]);
        assert_eq!(names(&d.swatches, |w| &w.name), ["Checks", "Red"]);
        assert_eq!(names(&d.swatch_groups, |g| &g.name), ["Leaves"]);
        assert_eq!(names(&d.swatch_groups[0].swatches, |w| &w.name), ["Green"]);
        assert_eq!(names(&vectorcraft_brush::library(&d), |b| &b.name), ["Leaves"]);
        assert!(d.symbol_pixel_aligned("Dot"));
        assert_eq!(d.unknown[SYMBOL_PIXEL_ALIGNED].as_object().map(Map::len), Some(1), "the options of a symbol left out go with it");
    }

    /// A document without a brush library of its own has the default brushes, which are left out too.
    #[test]
    fn unused_default_brushes_are_left_out() {
        let mut d = doc_of(vec![filled(2, Paint::None)]);
        d.unknown.remove(vectorcraft_brush::DOC_KEY);
        assert!(!vectorcraft_brush::library(&d).is_empty());
        assert!(vectorcraft_brush::library(&with_used_resources(d)).is_empty());
    }

    #[test]
    fn only_the_used_default_brush_stays() {
        let name = vectorcraft_brush::defaults().iter().find(|b| b.art().is_empty()).unwrap().name.as_str();
        let mut n = open_path(2, Paint::None);
        n.appearance.stroke_mut().unwrap().brush = Some(name.into());
        let mut d = doc_of(vec![n]);
        d.unknown.remove(vectorcraft_brush::DOC_KEY);

        let d = with_used_resources(d);
        assert_eq!(names(&vectorcraft_brush::library(&d), |b| &b.name), [name]);
    }

    #[test]
    fn a_brush_keeps_the_swatch_of_its_hidden_open_fill() {
        let mut brushed = open_path(2, Paint::None);
        brushed.appearance.stroke_mut().unwrap().brush = Some("Ink brush".into());
        let mut d = doc_of(vec![brushed]);
        let art = open_path(3, linked("Ink"));
        let kind = BrushKind::Art(vectorcraft_brush::ArtBrush { art, ..Default::default() });
        vectorcraft_brush::store(&mut d, &[Brush { name: "Ink brush".into(), kind }]);
        d.swatches.push(ink("Ink"));
        d.setup.dont_fill_open_paths = true;

        let d = with_used_resources(d.with_open_fills_hidden().into_owned());
        assert_eq!(names(&d.swatches, |w| &w.name), ["Ink"]);
    }

    #[test]
    fn a_used_packaging_swatch_keeps_the_whole_role_table() {
        use vectorcraft_addons::packaging::roles::RoleTable;

        let table = json!({"cut": "Knife", "crease": "Cut", "partialCut": "Score", "perforation": "Perf"});
        for (fill, used) in [(linked("Cut"), true), (Paint::None, false)] {
            let mut d = doc_of(vec![filled(2, fill)]);
            d.swatches.push(ink("Cut"));
            d.unknown.insert(ROLES_KEY.into(), table.clone());

            let d = with_used_resources(d);
            assert_eq!(d.unknown.get(ROLES_KEY), used.then_some(&table));
            if used {
                assert_eq!(RoleTable::of(&d).role_of_swatch("Cut"), Some(Role::Crease));
            }
        }

        let name = Role::Cut.name();
        let mut d = doc_of(vec![filled(2, linked(name))]);
        d.swatches.push(ink(name));
        let table = json!({(Role::Cut.id()): "Knife"});
        d.unknown.insert(ROLES_KEY.into(), table.clone());
        let before = RoleTable::of(&d).role_of_swatch(name);
        assert_eq!(before, None);

        let d = with_used_resources(d);
        assert_eq!(d.unknown.get(ROLES_KEY), Some(&table));
        assert_eq!(RoleTable::of(&d).role_of_swatch(name), before);
    }

    #[test]
    fn symbol_set_densities_stay_for_objects_on_layers() {
        let mut d = doc_of(vec![filled(2, Paint::None)]);
        let key = Document::SYMBOL_SET_DENSITY_KEY;
        d.unknown.insert(key.into(), json!({"2": 2.0, "99": 4.0}));

        let d = with_used_resources(d);
        assert_eq!(d.unknown[key], json!({"2": 2.0}));
    }

    /// The density of a set in the art of a symbol stays with the symbol, and one in an opacity mask with
    /// the masked object.
    #[test]
    fn symbol_set_densities_stay_for_the_stored_art_that_stays() {
        let mask = vectorcraft_doc::OpacityMask::new(filled(3, Paint::None), true);
        let mut d = doc_of(vec![instance(2, "Card").with_mask(Some(Box::new(mask)))]);
        d.symbols = vec![symbol("Card", filled(4, Paint::None)), symbol("Unused", filled(5, Paint::None))];
        let key = Document::SYMBOL_SET_DENSITY_KEY;
        d.unknown.insert(key.into(), json!({"3": 3.0, "4": 4.0, "5": 5.0}));

        let d = with_used_resources(d);
        assert_eq!(d.unknown[key], json!({"3": 3.0, "4": 4.0}));
    }

    /// The density of a set in the art of a brush stays while an object uses the brush.
    #[test]
    fn symbol_set_densities_stay_for_the_art_of_the_brushes_used() {
        let mut brushed = filled(2, Paint::None);
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        look.stroke_mut().unwrap().brush = Some("Leaves".into());
        brushed.appearance = look.into();
        let mut d = doc_of(vec![brushed]);
        let brush = |name: &str, id: u64| {
            let mut b = vectorcraft_brush::defaults().iter().find(|b| !b.art().is_empty()).unwrap().clone();
            b.name = name.into();
            b.art_mut().into_iter().for_each(|art| *art = filled(id, Paint::None));
            b
        };
        vectorcraft_brush::store(&mut d, &[brush("Leaves", 20), brush("Unused", 30)]);
        let key = Document::SYMBOL_SET_DENSITY_KEY;
        d.unknown.insert(key.into(), json!({"20": 2.0, "30": 3.0}));

        let d = with_used_resources(d);
        assert_eq!(d.unknown[key], json!({"20": 2.0}));
    }

    /// The document's redefined Normal styles decide how type without other styles looks.
    #[test]
    fn styles_stay_when_used_and_the_normal_styles_always() {
        let mut styled = filled(2, Paint::None);
        styled.extras_mut().graphic_style = Some(7);
        let mut d = doc_of(vec![styled]);
        let style = |name: &str, id: u32| GraphicStyle { id, ..GraphicStyle::new(name, Appearance::basic(linked(name), Paint::None, 1.0)) };
        d.graphic_styles = vec![style("Glow", 7), style("Unused", 8)].into();
        let fill = |name: &str| Map::from_iter([("fill".to_string(), serde_json::to_value(linked(name)).unwrap())]);
        d.char_styles = vec![TextStyleDef::new(NORMAL_CHAR, fill("Text ink")), TextStyleDef::new("Unused", fill("Unused"))].into();
        d.para_styles = vec![TextStyleDef::new("Unused", Map::new())].into();
        d.swatches = ["Glow", "Text ink", "Unused"].map(ink).to_vec().into();

        let d = with_used_resources(d);
        assert_eq!(names(&d.graphic_styles, |g| &g.name), ["Glow"]);
        assert_eq!(names(&d.char_styles, |s| &s.name), [NORMAL_CHAR]);
        assert!(d.para_styles.is_empty());
        assert_eq!(names(&d.swatches, |w| &w.name), ["Glow", "Text ink"]);
    }

    #[test]
    fn the_default_graphic_style_keeps_its_swatch_without_an_id() {
        let mut d = doc_of(vec![filled(2, Paint::None)]);
        d.graphic_styles = vec![GraphicStyle::new(DEFAULT_GRAPHIC_STYLE, Appearance::basic(linked("Ink"), Paint::None, 1.0))].into();
        d.swatches.push(ink("Ink"));

        let d = with_used_resources(d);
        assert_eq!(names(&d.graphic_styles, |g| &g.name), [DEFAULT_GRAPHIC_STYLE]);
        assert_eq!(names(&d.swatches, |w| &w.name), ["Ink"]);
    }

    #[test]
    fn objects_keep_the_paragraph_sets_and_svg_filters_they_use() {
        let kinsoku = |name: &str| KinsokuSet { name: name.into(), ..Default::default() };
        let mojikumi = |name: &str| MojikumiSet::new(name.into(), Mojikumi::None);
        let filter = |name: &str| SvgFilter { name: name.into(), xml: "<filter/>".into() };
        let mut text = TextObject::point(Point::ZERO, "Text", Default::default());
        text.para.kinsoku_set = Some(Arc::new(kinsoku("Breaks")));
        text.para.mojikumi_set = Some(Arc::new(mojikumi("Spacing")));
        let mut n = Node::new(NodeId(2), NodeKind::Text(Box::new(text)));
        n.appearance.effects.push(Effect { id: Appearance::SVG_FILTER.into(), params: json!({"name": "Shadow"}), visible: true });
        let mut d = doc_of(vec![n]);
        d.kinsoku_sets = vec![kinsoku("Breaks"), kinsoku("Unused")].into();
        d.mojikumi_sets = vec![mojikumi("Spacing"), mojikumi("Unused")].into();
        d.svg_filters = vec![filter("Shadow"), filter("Unused")];

        let d = with_used_resources(d);
        assert_eq!(names(&d.kinsoku_sets, |set| &set.name), ["Breaks"]);
        assert_eq!(names(&d.mojikumi_sets, |set| &set.name), ["Spacing"]);
        assert_eq!(names(&d.svg_filters, |filter| &filter.name), ["Shadow"]);
    }

    #[test]
    fn normal_paragraph_style_keeps_the_sets_it_names() {
        let text = TextObject::point(Point::ZERO, "Text", Default::default());
        let mut d = doc_of(vec![Node::new(NodeId(2), NodeKind::Text(Box::new(text)))]);
        let kinsoku = |name: &str| KinsokuSet { name: name.into(), ..Default::default() };
        let mojikumi = |name: &str| MojikumiSet::new(name.into(), Mojikumi::None);
        d.kinsoku_sets = vec![kinsoku("Breaks"), kinsoku("Unused")].into();
        d.mojikumi_sets = vec![mojikumi("Spacing"), mojikumi("Unused")].into();
        let attrs = Map::from_iter([("kinsoku_set".into(), json!({"name": "Breaks"})), ("mojikumi_set".into(), json!({"name": "Spacing"}))]);
        d.para_styles = vec![TextStyleDef::new(NORMAL_PARA, attrs)].into();

        let d = with_used_resources(d);
        assert_eq!(names(&d.kinsoku_sets, |set| &set.name), ["Breaks"]);
        assert_eq!(names(&d.mojikumi_sets, |set| &set.name), ["Spacing"]);
    }

    /// What the document's lists say about other objects goes with those objects.
    #[test]
    fn records_about_other_objects_are_left_out() {
        let mut d = doc_of(vec![filled(2, Paint::None)]);
        let (kept, other) = (NodeId(2), NodeId(99));
        let selection = |name: &str, objects: &[NodeId]| SavedSelection { name: name.into(), objects: objects.to_vec() };
        d.saved_selections = vec![selection("Both", &[kept, other]), selection("Other", &[other])].into();
        let asset = |id, name: &str, nodes: &[NodeId]| ExportAsset { id, name: name.into(), nodes: nodes.to_vec(), format_3d: None };
        d.assets = vec![asset(3, "Both", &[kept, other]), asset(4, "Other", &[other])];
        d.views = vec![SavedView { name: "Corner".into(), center: Point::ZERO, zoom: 1.0, rotation: 0.0 }];
        d.svg_filters = vec![SvgFilter { name: "Shadow".into(), xml: "<filter/>".into() }];
        d.export_settings.insert("folder".into(), json!("/home/person/out"));
        d.unknown.insert("otherApp".into(), json!("data"));
        d.unknown.insert(perspective::DOC_KEY.into(), json!({}));
        let variable = |name: &str| Variable { name: name.into(), kind: VariableKind::Visibility };
        d.variables.variables = vec![variable("shown"), variable("price")];
        d.variables.bindings = BTreeMap::from([(kept, BTreeSet::from(["shown".to_string()])), (other, BTreeSet::from(["price".to_string()]))]);
        let set = |name: &str, bound: &[&str]| DataSet {
            name: name.into(),
            values: bound.iter().map(|v| ((*v).to_string(), DataValue::Visible(true))).collect(),
        };
        d.variables.datasets = vec![set("One", &["shown", "price"]), set("Two", &["price"])];
        d.variables.active_dataset = Some("One".into());
        assert_eq!(with_used_resources(d.clone()).variables.active_dataset.as_deref(), Some("One"));
        d.variables.active_dataset = Some("Two".into());

        let d = with_used_resources(d);
        assert_eq!(*d.saved_selections, [selection("Both", &[kept])]);
        assert_eq!(d.assets, [asset(3, "Both", &[kept])]);
        assert_eq!((d.views.len(), d.svg_filters.len(), d.export_settings.len()), (0, 0, 0));
        assert_eq!(d.unknown.keys().collect::<Vec<_>>(), [vectorcraft_brush::DOC_KEY, perspective::DOC_KEY]);
        assert_eq!(d.variables.variables, [variable("shown")]);
        assert_eq!(d.variables.bindings.keys().collect::<Vec<_>>(), [&kept]);
        assert_eq!(d.variables.datasets, [set("One", &["shown"])]);
        assert_eq!(d.variables.active_dataset, None);
    }

    /// A variant is a symbol of its own without its base symbol, and keeps its link with it.
    #[test]
    fn a_variant_keeps_its_link_only_with_its_base_symbol() {
        let link = SymbolVariant { of: "Card".into(), swaps: vec![] };
        for (nodes, linked) in [(vec![instance(2, "Changed")], false), (vec![instance(2, "Changed"), instance(3, "Card")], true)] {
            let mut d = doc_of(nodes);
            d.symbols = vec![symbol("Card", filled(10, Paint::None)), symbol("Changed", filled(11, Paint::None))];
            d.set_symbol_variant("Changed", Some(&link));
            let d = with_used_resources(d);
            assert_eq!(names(&d.symbols, |s| &s.name).contains(&"Card"), linked);
            assert_eq!(d.symbol_variants(), if linked { vec![("Changed".to_string(), link.clone())] } else { vec![] });
        }
    }

    /// The pattern being edited stays while its editing layer does, as the layer is drawn by it, and so do
    /// the Symbol Set Densities of the tile that Cancel puts back.
    #[test]
    fn the_pattern_being_edited_stays_with_its_layer() {
        for (layer, kept) in [(NodeId(1), vec!["Tile"]), (NodeId(50), vec![])] {
            let mut d = doc_of(vec![filled(2, Paint::None)]);
            add_pattern(&mut d, PatternDef::new("Tile", vec![Arc::new(filled(16, Paint::None))]));
            d.swatches.push(ink("Red"));
            let original = Some(PatternDef::new("Tile", vec![Arc::new(filled(17, linked("Red")))]));
            d.pattern_edit = Some(PatternEdit { pattern: "Tile".into(), layer, original });
            let key = Document::SYMBOL_SET_DENSITY_KEY;
            d.unknown.insert(key.into(), json!({"17": 2.0}));
            let d = with_used_resources(d);
            assert_eq!(names(&d.patterns, |p| &p.name), kept);
            assert_eq!(d.unknown.get(key).is_some(), !kept.is_empty(), "the density of a set in that tile");
            // Cancel puts the tile from before the edit back, with its swatch.
            assert_eq!(names(&d.swatches, |w| &w.name).contains(&"Red"), !kept.is_empty());
            assert_eq!(d.pattern_edit.and_then(|edit| edit.original).is_some(), !kept.is_empty());
        }
    }

    /// The paints that an image is colorized with, that an instance gives its art and that a Repeater
    /// colors its copies with lead to resources too.
    #[test]
    fn paints_kept_beside_the_appearance_count_as_used() {
        let mut image = filled(2, Paint::None);
        image.extras_mut().colorize = Some(Box::new(linked("Spot")));
        let mut colored = instance(3, "Card");
        let (fill, stroke) = (Some(pattern_paint("Checks")), Some(linked("Edge")));
        colored.extras_mut().symbol_overrides = vec![SymbolOverride { fill, stroke, ..Default::default() }];
        let mut repeated = filled(4, Paint::None);
        repeated.extras_mut().repeater_color = Some(Box::new(linked("Copies")));
        let mut d = doc_of(vec![image, colored, repeated]);
        d.symbols = vec![symbol("Card", filled(10, Paint::None))];
        add_pattern(&mut d, PatternDef::new("Checks", vec![Arc::new(filled(16, Paint::None))]));
        d.swatches = ["Spot", "Edge", "Copies", "Unused"].map(ink).to_vec().into();

        let d = with_used_resources(d);
        assert_eq!(names(&d.swatches, |w| &w.name), ["Spot", "Edge", "Copies"]);
        assert_eq!(names(&d.patterns, |p| &p.name), ["Checks"]);
    }

    /// The tones of a Duotone name swatches, and a Shaper face that is hidden now takes its look again
    /// when it reappears.
    #[test]
    fn duotone_tones_and_hidden_shaper_faces_count_as_used() {
        let mut toned = filled(2, Paint::None);
        toned.appearance.effects.push(Effect { id: DUOTONE.into(), params: json!({"tones": [{"swatch": "Tone"}]}), visible: true });
        let mut shaped = filled(3, Paint::None);
        let face = |name: &str, erase: bool| FaceEdit {
            selector: FaceSelector { sources: vec![0], anchor: Point::ZERO },
            erase,
            erase_edges: false,
            paint_source: None,
            merge: None,
            paint: Some(Appearance::basic(linked(name), Paint::None, 1.0)),
        };
        shaped.extras_mut().shaper = Some(Box::new(ShaperSpec { faces: vec![face("Face", false), face("Erased", true)], edges: vec![] }));
        let mut d = doc_of(vec![toned, shaped]);
        d.swatches = ["Tone", "Face", "Erased"].map(ink).to_vec().into();
        assert_eq!(names(&with_used_resources(d).swatches, |w| &w.name), ["Tone", "Face"]);
    }

    #[test]
    fn plug_in_effect_settings_keep_swatches_and_patterns() {
        let effect = |params| Effect { id: format!("{}paint", vectorcraft_plugins::PREFIX), params, visible: true };
        let mut n = filled(2, Paint::None);
        n.appearance.effects.push(effect(json!({"settings": [{"ink": "Object ink"}, "missing"]})));
        n.appearance.fill_mut().unwrap().effects.push(effect(json!(["Checks"])));
        n.appearance.stroke_mut().unwrap().effects.push(effect(json!("Stroke ink")));
        let mut d = doc_of(vec![n]);
        d.patterns.push(PatternDef::new("Checks", vec![Arc::new(filled(3, Paint::None))]));
        d.swatches = ["Object ink", "Stroke ink", "Unused"].map(ink).to_vec().into();

        let d = with_used_resources(d);
        assert_eq!(names(&d.patterns, |p| &p.name), ["Checks"]);
        assert_eq!(names(&d.swatches, |w| &w.name), ["Object ink", "Stroke ink"]);
    }

    #[test]
    fn copy_leaves_out_the_swatch_named_only_in_a_plug_in_effect() {
        let mut n = filled(2, Paint::None);
        let id = format!("{}paint", vectorcraft_plugins::PREFIX);
        n.appearance.effects.push(Effect { id, params: json!({"ink": "Ink"}), visible: true });
        let mut d = doc_of(vec![n.clone()]);
        d.swatches.push(ink("Ink"));

        assert!(super::super::Clipboard::gather(&d, vec![n]).swatches.is_empty());
    }

    /// A plug-in that paints can name a pattern that its settings don't, so all of them stay with it. One
    /// that only shapes keeps none.
    #[test]
    fn a_plug_in_effect_that_paints_keeps_every_swatch_and_pattern() {
        for (id, paints) in [("test.cutout.paints", true), ("test.cutout.shapes", false)] {
            let declared = if paints { r#","api":2,"paintOutput":true"# } else { "" };
            let manifest = format!(r#"{{"id":"{id}","name":"Test {id}","version":"1","kind":"effect"{declared},"params":{{}}}}"#);
            let module = wat::parse_str(vectorcraft_plugins::wat::returning(&manifest, r#"{"objects":[]}"#)).unwrap();
            vectorcraft_plugins::registry::install_bytes(&module).unwrap();
            let mut n = filled(2, Paint::None);
            n.appearance.effects.push(Effect { id: vectorcraft_plugins::effect::effect_id(id), params: json!({}), visible: true });
            let mut d = doc_of(vec![n]);
            d.patterns.push(PatternDef::new("Checks", vec![Arc::new(filled(3, linked("Tile ink")))]));
            d.swatches = ["Tile ink", "Other ink"].map(ink).to_vec().into();

            let d = with_used_resources(d);
            vectorcraft_plugins::registry::remove(id);
            let (patterns, swatches): (&[&str], &[&str]) = if paints { (&["Checks"], &["Tile ink", "Other ink"]) } else { (&[], &[]) };
            assert_eq!(names(&d.patterns, |p| &p.name), patterns, "{id}");
            assert_eq!(names(&d.swatches, |w| &w.name), swatches, "{id}");
        }
    }

    /// The preview of a linked image doesn't tell which spot plates the file has. The packaging roles stay
    /// with the swatches kept for it.
    #[test]
    fn spot_swatches_stay_with_an_image_that_shows_its_preview() {
        for preview in [true, false] {
            let bytes = Arc::new(vec![1, 2, 3]);
            let proxy = preview.then(|| bytes.clone());
            let blob = ImageBlob { mime: "image/png".into(), bytes, proxy, file_font: Default::default() };
            let link = Some(vectorcraft_doc::LinkInfo { path: "plates.eps".into(), ..Default::default() });
            let image =
                ImageObject { key: "plates".into(), width: 1, height: 1, xf: Affine::IDENTITY, link, placement: Default::default(), pixels: None };
            let mut d = doc_of(vec![Node::new(NodeId(2), NodeKind::Image(Box::new(image)))]);
            d.images.insert("plates".into(), blob);
            let cut = Role::Cut.name();
            d.swatches = vec![Swatch { spot: true, ..ink("Spot") }, Swatch { spot: true, ..ink(cut) }, ink("Process")].into();
            let roles = json!({(Role::Cut.id()): "Knife"});
            d.unknown.insert(ROLES_KEY.into(), roles.clone());
            let kept: &[&str] = if preview { &["Spot", cut] } else { &[] };
            let d = with_used_resources(d);
            assert_eq!(names(&d.swatches, |w| &w.name), kept);
            assert_eq!(d.unknown.get(ROLES_KEY), preview.then_some(&roles));
        }
    }

    /// Two stored brushes of one name have two names in the library, and a stroke names either.
    #[test]
    fn a_brush_whose_stored_name_repeats_stays_under_its_library_name() {
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        look.stroke_mut().unwrap().brush = Some("Ink 2".into());
        let mut brushed = filled(2, Paint::None);
        brushed.appearance = look.into();
        let mut d = doc_of(vec![brushed]);
        let brush = |note: f64| {
            let mut b = vectorcraft_brush::defaults().iter().find(|b| b.art().is_empty()).unwrap().clone();
            b.name = "Ink".into();
            let mut entry = serde_json::to_value(b).unwrap();
            entry["note"] = json!(note);
            entry
        };
        d.unknown.insert(vectorcraft_brush::DOC_KEY.into(), json!([brush(1.0), brush(2.0)]));

        let d = with_used_resources(d);
        assert_eq!(names(&vectorcraft_brush::library(&d), |b| &b.name), ["Ink 2"]);
        assert_eq!(d.unknown[vectorcraft_brush::DOC_KEY][0]["note"], 2.0, "the second of the two");
    }

    #[test]
    fn naming_a_brush_template_source_keeps_other_stored_fields() {
        let brushed = |id, name: &str| {
            let mut n = filled(id, Paint::None);
            n.appearance.stroke_mut().unwrap().brush = Some(name.into());
            n
        };
        let mut d = doc_of(vec![brushed(2, "Template"), brushed(3, "Plain"), brushed(10, "Pattern")]);
        d.symbols = vec![symbol("Card", filled(4, Paint::None)), symbol("Changed", filled(5, Paint::None))];
        d.set_symbol_variant("Changed", Some(&SymbolVariant { of: "Card".into(), swaps: vec![] }));
        let mut repeat = RepeatSpec::repeater(vec![Arc::new(instance(6, "Changed"))], Arc::new(filled(7, Paint::None)));
        let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("expected a Repeater") };
        grid.geometry = vectorcraft_doc::repeater::RepeaterGeometry::Template;
        let brush = |name: &str, art| {
            let kind = BrushKind::Art(vectorcraft_brush::ArtBrush { art, ..Default::default() });
            let mut entry = serde_json::to_value(Brush { name: name.into(), kind }).unwrap();
            entry["note"] = json!(name);
            entry
        };
        let repeater = Node::new(NodeId(8), NodeKind::Repeat(repeat));
        let template = brush("Template", repeater.clone());
        let plain = brush("Plain", filled(9, Paint::None));
        let fill = Paint::solid(Color::WHITE);
        let corner = Node::group(NodeId(12), vec![Arc::new(repeater), Arc::new(open_path(13, fill.clone()))]);
        let kind = BrushKind::Pattern(vectorcraft_brush::PatternBrush {
            side: filled(11, Paint::None),
            outer_corner: Some(corner),
            inner_corner: None,
            ..Default::default()
        });
        let mut pattern = serde_json::to_value(Brush { name: "Pattern".into(), kind }).unwrap();
        pattern["note"] = json!("Corner");
        d.unknown.insert(vectorcraft_brush::DOC_KEY.into(), json!([template, plain, pattern]));
        d.setup.dont_fill_open_paths = true;

        let d = with_used_resources(d.with_open_fills_hidden().into_owned());
        let stored = &d.unknown[vectorcraft_brush::DOC_KEY];
        let library = vectorcraft_brush::parse_library(stored);
        let NodeKind::Repeat(repeat) = &library[0].art()[0].kind else { panic!("expected a Repeater") };
        assert_eq!(repeat.source[0].name.as_deref(), Some("Card"));
        assert_eq!(stored[0]["note"], "Template");
        assert_eq!(stored[1], plain);
        let BrushKind::Pattern(pattern) = &library[2].kind else { panic!("expected a pattern brush") };
        let corner = pattern.outer_corner.as_ref().unwrap().children().unwrap();
        let NodeKind::Repeat(repeat) = &corner[0].kind else { panic!("expected a Repeater") };
        assert_eq!(repeat.source[0].name.as_deref(), Some("Card"));
        assert_eq!(corner[1].appearance.fill_paint(), fill);
        assert!(pattern.inner_corner.is_none());
        assert_eq!(stored[2]["note"], "Corner");
    }

    /// Naming a template source in an opacity mask that objects of a layer and of a pattern share leaves
    /// them one mask.
    #[test]
    fn naming_a_template_source_keeps_opacity_masks_shared() {
        let mut repeat = RepeatSpec::repeater(vec![Arc::new(instance(6, "Changed"))], Arc::new(filled(7, Paint::None)));
        let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("expected a Repeater") };
        grid.geometry = vectorcraft_doc::repeater::RepeaterGeometry::Template;
        let mask = vectorcraft_doc::OpacityMask::new(Node::new(NodeId(8), NodeKind::Repeat(repeat)), true);
        let masked = |id| filled(id, Paint::None).with_mask(Some(Box::new(mask.clone())));
        let mut d = doc_of(vec![masked(2), masked(3)]);
        d.patterns = vec![PatternDef::new("Marks", vec![Arc::new(masked(4))])];

        name_after_bases(&mut d, &mut [], &VariantBases::from([("Changed".to_string(), "Card".to_string())]));
        let objects = d.layers[0].children().unwrap().iter().chain(&d.patterns[0].art);
        let arts: Vec<&Arc<Node>> = objects.map(|n| &n.extras().mask.as_ref().unwrap().art).collect();
        assert_eq!(arts.iter().filter(|art| Arc::ptr_eq(art, arts[0])).count(), 3);
        let NodeKind::Repeat(named) = &arts[0].kind else { panic!("expected a Repeater") };
        assert_eq!(named.source[0].name.as_deref(), Some("Card"));
    }
}
