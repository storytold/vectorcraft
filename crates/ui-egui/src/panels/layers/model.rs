use std::borrow::Cow;
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash as _, Hasher as _};
use std::ops::Deref;

use craft::behavior::IconId;
use craft::keymap::Mods;
pub(super) use craft::layers::ui::filter::{FilterObject, FilterState};
use craft::layers::ui::filter::{LayerFilter, SmartSource};
use craft::layers::ui::panel::MenuTarget;
use craft::layers::ui::tree::{
    LayerInfo, LayerKind, LayerPart, LayerProperties, LayerRowKey, LayerSelection, LayerTree, LayerView, SubRowGroup, SubRows,
};
use craft::theme::LabelColor;
use craft::ui::contract::{Entry, PlainData, ReorderMove};
use craft::ui::list::LabelUnderline;
use craft::ui::style::DataColor;
use vectorcraft_doc::{Guide, LAYER_COLORS, LayerColor};
use vectorcraft_engine::{DocState, OpenRows};

use super::{Arc, Color32, Document, LiveShape, Node, NodeId, NodeKind, PanelOptions, Value, VectorcraftApp};

/// The layer color each label color of the row menu's Label Color submenu and the eye menu sets, by its
/// [`LAYER_COLORS`] name: the named layer color nearest the label.
///
/// | Label   | Layer color |
/// |---------|-------------|
/// | Red     | Red         |
/// | Orange  | Orange      |
/// | Yellow  | Yellow      |
/// | Green   | Green       |
/// | Seafoam | Teal        |
/// | Blue    | Blue        |
/// | Indigo  | Dark Blue   |
/// | Magenta | Magenta     |
/// | Fuchsia | Purple      |
/// | Violet  | Violet      |
/// | Gray    | Gray        |
///
/// No Color sets [`NO_LABEL_COLOR`].
const LABEL_LAYER_COLORS: [(LabelColor, &str); 11] = [
    (LabelColor::Red, "Red"),
    (LabelColor::Orange, "Orange"),
    (LabelColor::Yellow, "Yellow"),
    (LabelColor::Green, "Green"),
    (LabelColor::Seafoam, "Teal"),
    (LabelColor::Blue, "Blue"),
    (LabelColor::Indigo, "Dark Blue"),
    (LabelColor::Magenta, "Magenta"),
    (LabelColor::Fuchsia, "Purple"),
    (LabelColor::Violet, "Violet"),
    (LabelColor::Gray, "Gray"),
];

/// The layer color No Color sets: Light Blue, the color of a new document's first layer.
const NO_LABEL_COLOR: &str = "Light Blue";

/// The [`LAYER_COLORS`] name of the layer color label `label` sets ([`LABEL_LAYER_COLORS`]; `None`, No Color:
/// [`NO_LABEL_COLOR`]).
pub(super) fn label_layer_color(label: Option<LabelColor>) -> &'static str {
    label.and_then(|label| LABEL_LAYER_COLORS.iter().find(|(l, _)| *l == label)).map_or(NO_LABEL_COLOR, |(_, name)| name)
}

/// The label color a layer of color `color` shows in its eye cell and checks in the Label Color submenu: the label
/// that sets it ([`label_layer_color`]), else none.
pub(super) fn label_of(color: LayerColor) -> Option<LabelColor> {
    let LayerColor::Preset(i) = color else { return None };
    let (name, _) = LAYER_COLORS.get(usize::from(i))?;
    LABEL_LAYER_COLORS.iter().find(|(_, n)| n == name).map(|(label, _)| *label)
}

/// The name painted for a row in `lang`: generated `<Kind>` and EPS page names are translated, otherwise it is
/// user data (an unnamed text object shows its text, which can look like `<Path>`; only an empty
/// one is called `<Text>`).
pub(super) fn painted_name(n: &Node, name: &str, lang: crate::i18n::Lang) -> String {
    if let Some(number) = n.extras().auto_layer_name
        && let Some(stored) = n.name.as_deref()
        && stored == format!("Layer {number}")
    {
        return crate::i18n::numbered_label(lang, stored).into_owned();
    }
    let generated = n.name.is_none() && !matches!(&n.kind, NodeKind::Text(t) if t.runs.iter().any(|r| !r.text.is_empty()));
    if generated && let Some(inner) = name.strip_prefix('<').and_then(|s| s.strip_suffix('>')) {
        return format!("<{}>", crate::i18n::tr(lang, inner));
    }
    name.to_string()
}

/// The name the panel shows for `n` in `lang`: its XML ID while Identify Objects By is XML ID,
/// otherwise [`painted_name`].
pub(crate) fn shown_name(app: &VectorcraftApp, n: &Node, lang: crate::i18n::Lang) -> String {
    listed_name(n, by_xml_id(app), lang)
}

/// The glyph of a horizontal ruler guide's row: a line across from a ruler.
const HORIZONTAL_GUIDE_ICON: &str = "dc-guide-horizontal";

/// The glyph of a vertical ruler guide's row: a line down from a ruler.
const VERTICAL_GUIDE_ICON: &str = "dc-guide-vertical";

/// Whether Identify Objects By is XML ID.
pub(crate) fn by_xml_id(app: &VectorcraftApp) -> bool {
    app.session.prefs.identify_objects_by == "xmlId"
}

/// [`shown_name`] with Identify Objects By read as `xml_id`.
fn listed_name(n: &Node, xml_id: bool, lang: crate::i18n::Lang) -> String {
    let label = n.identify_label(xml_id);
    if xml_id { label } else { painted_name(n, &label, lang) }
}

/// Whether `n` gets rows for what it holds (a compound path's paths are one object).
pub(super) fn opens(n: &Node, opts: &PanelOptions) -> bool {
    match n.kind {
        NodeKind::Compound { .. } => false,
        // Ruler guide nodes are not object rows (a layer's guide rows are counted by its caller).
        _ => n.children().is_some_and(|c| c.iter().any(|c| !c.is_ruler_guide() && (!opts.layers_only || c.is_layer()))),
    }
}

/// A filter value with a control-channel name (`ui.layersFilter`'s parameters).
pub(super) trait FilterName: Copy + PartialEq {
    /// The parameter name.
    fn param(self) -> &'static str;
}

impl FilterName for FilterObject {
    fn param(self) -> &'static str {
        self.name()
    }
}

impl FilterName for FilterState {
    fn param(self) -> &'static str {
        self.name()
    }
}

// PLAN: the sheet drops `names`; document-panels-w8's `set_filter` answers with the ticked names through it.
/// The parameter names of the ones of `all` in `on`, in `all`'s order.
pub(super) fn names<T: FilterName>(all: &[T], on: &[T]) -> Vec<&'static str> {
    all.iter().filter(|t| on.contains(t)).map(|t| t.param()).collect()
}

/// The list `key` of `p` read by the parameter names of `all`, in `all`'s order: `None` when `p`
/// leaves it out or sets it to null, and an error when it is anything other than an array of
/// those names.
pub(super) fn parse_names<T: FilterName>(p: &Value, key: &str, all: &[T]) -> Result<Option<Vec<T>>, String> {
    let given = match p.get(key) {
        None | Some(Value::Null) => return Ok(None),
        Some(v) => {
            v.as_array().and_then(|a| a.iter().map(|name| all.iter().find(|t| Some(t.param()) == name.as_str()).copied()).collect::<Option<Vec<T>>>())
        }
    };
    let Some(given) = given else {
        let names: Vec<&str> = all.iter().map(|t| t.param()).collect();
        return Err(format!("`{key}` must be an array of these names: {}", names.join(", ")));
    };
    Ok(Some(all.iter().copied().filter(|t| given.contains(t)).collect()))
}

/// The isolated node `id`, which heads the rows in isolation mode, with whether it is its parent's
/// clipping path, and the color of the layer holding it and whether the layers and groups around it
/// are visible. None when `id` is not in `doc`.
pub(super) fn isolated_root(doc: &Document, id: NodeId) -> Option<(&Arc<Node>, bool, (Color32, bool))> {
    let path = doc.index_path(id)?;
    let (first, rest) = path.split_first()?;
    let mut cur = doc.layers.get(*first)?;
    let (mut clip_path, mut colour, mut shown) = (false, Color32::PLACEHOLDER, true);
    for &i in rest {
        if let NodeKind::Layer { color, .. } = &cur.kind {
            let [r, g, b] = color.rgb();
            colour = Color32::from_rgb(r, g, b);
        }
        shown &= cur.visible;
        clip_path = i == 0 && cur.clips();
        cur = cur.children()?.get(i)?;
    }
    Some((cur, clip_path, (colour, shown)))
}

/// Whether a row's name is italic: a layer whose Layer Options › Print is off does not print, and
/// the panel shows that in its name, as the reference application does (a template layer's Print is
/// off too).
fn prints_italic(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Layer { printable: false, .. })
}

/// What the row of `n` is: the kinds the Objects filter tells apart. Paths take plain paths, the
/// paths whose corners Live Corners cut and compound paths; Shapes take live rectangles, ellipses,
/// polygons and lines; a path made into a guide is neither.
fn kind_of(n: &Node) -> LayerKind {
    match &n.kind {
        NodeKind::Layer { .. } => LayerKind::Layer,
        NodeKind::Group { .. } => LayerKind::Group,
        NodeKind::Path { guide: true, .. } => LayerKind::Object,
        NodeKind::Path { live, .. } if live.as_deref().is_some_and(|l| !matches!(l, LiveShape::Path { .. })) => LayerKind::Shape,
        NodeKind::Path { .. } | NodeKind::Compound { .. } => LayerKind::Path,
        NodeKind::Text(_) => LayerKind::Text,
        NodeKind::Image(_) => LayerKind::Image,
        _ => LayerKind::Object,
    }
}

/// Whether `n` has an effect, shown or hidden, on the object itself or on one of its fills or strokes.
fn has_effects(n: &Node) -> bool {
    !n.appearance.effects.is_empty() || n.appearance.items.iter().any(|i| !i.effects().is_empty())
}

/// Whether `n` is placed linked: a placed document, or an image with a link.
fn linked(n: &Node) -> bool {
    match &n.kind {
        NodeKind::PlacedDocument(_) => true,
        NodeKind::Image(im) => im.link.is_some(),
        _ => false,
    }
}

/// What the row of `n` shows of `n` itself, besides its thumbnail and the selection: what [`LayerRows::node_info`] and
/// the row's cells read from it.
#[derive(PartialEq)]
struct RowLook {
    name: String,
    kind: LayerKind,
    visible: bool,
    locked: bool,
    /// A layer's color, Template, Print, Preview and clipping mask.
    layer: Option<([u8; 3], bool, bool, bool, bool)>,
    /// Whether a ruler guide is vertical, which names its row and picks its glyph.
    vertical_guide: Option<bool>,
    /// Whether the object is a blend, whose rows end with its spine's.
    blend: bool,
    clips: bool,
    masked: bool,
    effects: bool,
    linked: bool,
    styled: bool,
}

impl RowLook {
    fn of(n: &Node, xml_id: bool, lang: crate::i18n::Lang) -> Self {
        let layer = match &n.kind {
            NodeKind::Layer { color, template, printable, preview, clip, .. } => Some((color.rgb(), *template, *printable, *preview, *clip)),
            _ => None,
        };
        RowLook {
            name: listed_name(n, xml_id, lang),
            kind: kind_of(n),
            visible: n.visible,
            locked: n.locked,
            layer,
            vertical_guide: match n.kind {
                NodeKind::RulerGuide { vertical, .. } => Some(vertical),
                _ => None,
            },
            blend: matches!(n.kind, NodeKind::Blend { .. }),
            clips: n.clips(),
            masked: n.extras().mask.is_some(),
            effects: has_effects(n),
            linked: linked(n),
            styled: super::rows::has_styled_target(n),
        }
    }
}

/// Whether the Layers panel lists other rows for document `b` than for document `a`, or shows a row differently, with
/// Identify Objects By read as `xml_id` and names in `lang`: the tree's objects in order, what [`RowLook`] reads of
/// each, and the opacity mask being edited. Thumbnails are not compared. An object both documents hold in the same
/// `Arc` is not read, so for a drag that moves one object only that object and the objects holding it are compared.
pub(crate) fn rows_differ(a: &Document, b: &Document, xml_id: bool, lang: crate::i18n::Lang) -> bool {
    a.mask_edit != b.mask_edit || children_differ(&a.layers, &b.layers, xml_id, lang)
}

/// [`rows_differ`] for the objects `a` and `b` hold.
fn children_differ(a: &[Arc<Node>], b: &[Arc<Node>], xml_id: bool, lang: crate::i18n::Lang) -> bool {
    a.len() != b.len()
        || a.iter().zip(b).any(|(x, y)| {
            !Arc::ptr_eq(x, y)
                && (x.id != y.id
                    || RowLook::of(x, xml_id, lang) != RowLook::of(y, xml_id, lang)
                    || match (x.children(), y.children()) {
                        (Some(x), Some(y)) => children_differ(x, y, xml_id, lang),
                        (None, None) => false,
                        _ => true,
                    })
        })
}

/// A row of the Layers panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PlainData)]
pub enum RowId {
    /// A layer, sublayer, group or object.
    Node(#[plain_data(assume = "a node id is an integer")] NodeId),
    /// A ruler guide, by its index in the document's guides ([`Document::ruler_guides`]).
    Guide(usize),
    /// The spine of a blend, below the blend's key objects.
    Spine(#[plain_data(assume = "a node id is an integer")] NodeId),
}

/// The active document as the Layers panel lists it: the tree the panel reads. The app keeps it and
/// lists it again only when [`LayerRows::key`] changes.
#[derive(Clone, Debug, PlainData)]
pub(super) struct LayerRows {
    #[plain_data(assume = "a document is never changed behind its Arc: an edit makes a new one")]
    doc: Arc<Document>,
    opts: PanelOptions,
    /// Identify Objects By is XML ID.
    xml_id: bool,
    #[plain_data(assume = "a language is an index")]
    lang: crate::i18n::Lang,
    /// The rows open.
    #[plain_data(assume = "a set of node ids and a change count")]
    open: OpenRows,
    /// The highlighted rows.
    #[plain_data(assume = "node ids are integers")]
    highlighted: Vec<NodeId>,
    /// The current layer.
    #[plain_data(assume = "a node id is an integer")]
    current: Option<NodeId>,
    /// The selected ruler guides, by index.
    guides: Vec<usize>,
    /// The document's ruler guides ([`Document::ruler_guides`]).
    #[plain_data(assume = "a guide is numbers and ids")]
    ruler: Vec<Guide>,
    /// The index of each ruler guide node among them.
    #[plain_data(assume = "node ids are integers")]
    guide_rows: HashMap<NodeId, usize>,
    /// The selected objects.
    #[plain_data(assume = "node ids are integers")]
    selected: HashSet<NodeId>,
    /// The layers and sublayers whose visible, unlocked art ([`Node::layer_art`]) is all selected
    /// and not empty.
    #[plain_data(assume = "node ids are integers")]
    full: HashSet<NodeId>,
    /// The nodes that hold a selected object below them ([`super::rows::holding`]).
    #[plain_data(assume = "node ids are integers")]
    holding: HashSet<NodeId>,
    /// The selected blends, in selection order.
    #[plain_data(assume = "node ids are integers")]
    blends: Vec<NodeId>,
    /// In isolation mode, the isolated node: the top row.
    #[plain_data(assume = "a node id is an integer")]
    root: Option<NodeId>,
    /// What the display order is built from ([`LayerRows::order_of`]).
    order: u64,
}

#[cfg(test)]
thread_local! {
    /// How many times [`LayerRows::children`] was asked on this thread.
    pub(super) static CHILDREN_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// [`LayerRows`] with the editing state of their document, for the panel's host code in one pass.
pub(super) struct DocLayers<'a> {
    st: &'a DocState,
    rows: Cow<'a, LayerRows>,
}

impl<'a> DocLayers<'a> {
    /// The rows of `st`, the document `app` shows, listed now.
    pub(super) fn new(app: &VectorcraftApp, st: &'a DocState) -> Self {
        Self { st, rows: Cow::Owned(LayerRows::new(app, st)) }
    }

    /// The rows of `st` as the app keeps them.
    pub(super) fn of(st: &'a DocState, rows: &'a LayerRows) -> Self {
        Self { st, rows: Cow::Borrowed(rows) }
    }

    /// The document's state.
    pub(super) fn state(&self) -> &'a DocState {
        self.st
    }
}

impl Deref for DocLayers<'_> {
    type Target = LayerRows;

    fn deref(&self) -> &LayerRows {
        &self.rows
    }
}

impl LayerRows {
    /// The rows of `st`, the document `app` shows.
    pub(super) fn new(app: &VectorcraftApp, st: &DocState) -> Self {
        let doc = &st.doc;
        let ruler = doc.ruler_guides();
        let guide_rows = ruler.iter().enumerate().filter_map(|(i, g)| Some((g.id?, i))).collect();
        let blends = st.selection.objects.iter().copied().filter(|id| doc.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::Blend { .. })));
        let selected: HashSet<NodeId> = st.selection.objects.iter().copied().collect();
        let root = st.isolation.and_then(|i| isolated_root(doc, i)).map(|(n, ..)| n.id);
        Self {
            order: Self::order_of(doc, &st.layers_open, app.ui.layers_panel.layers_only, root),
            doc: doc.clone(),
            opts: app.ui.layers_panel.clone(),
            xml_id: by_xml_id(app),
            lang: crate::i18n::current(),
            open: st.layers_open.clone(),
            highlighted: st.highlighted_rows(),
            current: st.current_layer(),
            guides: vectorcraft_engine::cmd::guide_indexes(doc, &st.selection.guides),
            ruler,
            guide_rows,
            full: super::rows::full_layers(doc, &selected),
            holding: super::rows::holding(doc, &selected),
            selected,
            blends: blends.collect(),
            root,
        }
    }

    /// A hash of everything the display order reads ([`LayerTree::children`] and [`LayerTree::is_open`]): the
    /// document, which an edit replaces and a selection change keeps (its ruler guides and an opacity mask being
    /// edited are in it), the open rows, Show Layers Only and the isolated node. The selection, the highlighted rows,
    /// the current layer, the names and the other Panel Options are not in it.
    fn order_of(doc: &Arc<Document>, open: &OpenRows, layers_only: bool, root: Option<NodeId>) -> u64 {
        let mut hasher = DefaultHasher::new();
        (Arc::as_ptr(doc) as usize, open.generation(), layers_only, root).hash(&mut hasher);
        hasher.finish()
    }

    /// What the rows of `st` are listed from: the document and its revision (which every edit and
    /// selection change moves), the open rows, isolation mode, the highlighted rows and the current
    /// layer, the Panel Options, Identify Objects By and the language.
    pub(super) fn key(app: &VectorcraftApp, st: &DocState) -> u64 {
        let mut hasher = DefaultHasher::new();
        let opts = &app.ui.layers_panel;
        (
            st.uid,
            st.revision,
            st.layers_open.generation(),
            st.isolation,
            &st.layer_rows,
            st.active_layer,
            opts,
            by_xml_id(app),
            crate::i18n::current(),
        )
            .hash(&mut hasher);
        hasher.finish()
    }

    /// The document.
    pub(super) fn doc(&self) -> &Arc<Document> {
        &self.doc
    }

    /// In isolation mode, the isolated node, which heads the rows.
    pub(super) fn root(&self) -> Option<NodeId> {
        self.root
    }

    /// Show Layers Only.
    pub(super) fn layers_only(&self) -> bool {
        self.opts.layers_only
    }

    /// The selected ruler guides, by index.
    pub(super) fn guides(&self) -> &[usize] {
        &self.guides
    }

    /// Whether any art is selected on the canvas.
    pub(super) fn selects_art(&self) -> bool {
        !self.selected.is_empty()
    }

    /// Whether object `id` is selected.
    pub(super) fn is_selected(&self, id: NodeId) -> bool {
        self.selected.contains(&id)
    }

    /// Whether `id` is a layer or sublayer whose visible, unlocked art is all selected and not
    /// empty.
    pub(super) fn is_full(&self, id: NodeId) -> bool {
        self.full.contains(&id)
    }

    /// Whether node `id` holds a selected object below it.
    pub(super) fn holds_selected(&self, id: NodeId) -> bool {
        self.holding.contains(&id)
    }

    /// The node ids a row menu's command acts on: every highlighted row when the menu's row is one of
    /// them, else the row's own node.
    pub(super) fn targets(&self, target: &MenuTarget<RowId>) -> Vec<u64> {
        let Some(LayerRowKey::Layer(row)) = &target.row else { return vec![] };
        let Some(id) = self.node_of(row) else { return vec![] };
        if self.highlighted.contains(&id) { self.highlighted.iter().map(|r| r.0).collect() } else { vec![id.0] }
    }

    /// The node row `row` stands for: a ruler guide's node, a spine's blend.
    pub(super) fn node_of(&self, row: &RowId) -> Option<NodeId> {
        match *row {
            RowId::Node(id) | RowId::Spine(id) => Some(id),
            RowId::Guide(i) => self.ruler.get(i).and_then(|g| g.id),
        }
    }

    /// The colour of the layer holding `id`.
    pub(super) fn color(&self, id: NodeId) -> DataColor {
        let [r, g, b] = self.doc.layer_color(id);
        DataColor::new(Color32::from_rgb(r, g, b))
    }

    /// Whether `id` and everything around it is visible.
    fn shown(&self, id: NodeId) -> bool {
        self.doc.ancestry(id).is_some_and(|a| a.iter().all(|i| self.doc.node(*i).is_some_and(|n| n.visible)))
    }

    /// Whether rows `moving` (objects only when `objects`) may land inside `group`: never into one of
    /// them or a row inside it, never into a locked layer or group or one inside a locked layer
    /// (`layer.move` refuses it), in isolation mode only inside the isolated art, and only where
    /// the group takes them ([`super::rows::takes`]).
    pub(super) fn lands_in(&self, group: NodeId, moving: &[NodeId], objects: bool) -> bool {
        let Some(g) = self.doc.node(group) else { return false };
        let around = self.doc.ancestry(group).unwrap_or_default();
        !moving.iter().any(|m| around.contains(m))
            && !vectorcraft_engine::cmd::locked_within(&self.doc, group)
            && self.root.is_none_or(|r| around.contains(&r))
            && super::rows::takes(g, objects, moving, &self.doc)
    }

    /// The ruler guide rows of `n`, under a layer before its art, the highest `guide.list` index first.
    fn guide_rows_of(&self, n: &Node) -> Vec<RowId> {
        if !n.is_layer() || self.opts.layers_only {
            return vec![];
        }
        let mut found: Vec<usize> =
            n.children().into_iter().flatten().filter(|c| c.is_ruler_guide()).filter_map(|c| self.guide_rows.get(&c.id).copied()).collect();
        found.sort_unstable_by(|a, b| b.cmp(a));
        found.into_iter().map(RowId::Guide).collect()
    }

    /// The rows inside `n`, top down: its ruler guides, its art (only layers with Show Layers Only on;
    /// ruler guide nodes are guide rows, not object rows), then a blend's spine, as Release leaves it.
    fn rows_in(&self, n: &Node) -> Vec<RowId> {
        let mut rows = self.guide_rows_of(n);
        if !opens(n, &self.opts) {
            return rows;
        }
        for c in n.children().into_iter().flatten().rev() {
            if !c.is_ruler_guide() && (!self.opts.layers_only || c.is_layer()) {
                rows.push(RowId::Node(c.id));
            }
        }
        if matches!(n.kind, NodeKind::Blend { .. }) {
            rows.push(RowId::Spine(n.id));
        }
        rows
    }

    fn node_info(&self, n: &Node) -> LayerInfo {
        let name = if self.doc.mask_edit.is_some_and(|m| m.layer == n.id) {
            tl!("<Opacity Mask>").to_string()
        } else {
            listed_name(n, self.xml_id, self.lang)
        };
        let mut info = LayerInfo::new(name, kind_of(n));
        info.visible = n.visible;
        info.dimmed = !self.shown(n.id) || n.is_template();
        info.locks.all = n.locked;
        info.color = Some(self.color(n.id));
        if let NodeKind::Layer { color, .. } = &n.kind {
            info.label = label_of(*color);
        }
        info.view = if n.is_template() {
            LayerView::Template
        } else if matches!(n.kind, NodeKind::Layer { preview: false, .. }) {
            LayerView::Outline
        } else {
            LayerView::Preview
        };
        info.italic = prints_italic(n);
        // A clipping path's name is underlined, a masked object's with a dashed line.
        let parent = self.doc.parent_of(n.id).and_then(|p| self.doc.node(p));
        let clip_path = parent.is_some_and(|p| p.clips() && p.children().and_then(|c| c.first()).is_some_and(|c| c.id == n.id));
        info.underline = if clip_path {
            LabelUnderline::Solid
        } else if n.extras().mask.is_some() {
            LabelUnderline::Dashed
        } else {
            LabelUnderline::None
        };
        info.thumbnail = self.opts.thumb(n);
        info.has_effects = has_effects(n);
        info.smart = linked(n).then_some(SmartSource::Linked);
        info
    }

    /// The highlighted rows, then the selected ruler guides, then the spines of the selected blends.
    pub(super) fn chosen(&self) -> Vec<RowId> {
        let nodes = self.highlighted.iter().copied().map(RowId::Node);
        let guides = self.guides.iter().map(|i| RowId::Guide(*i));
        nodes.chain(guides).chain(self.blends.iter().map(|id| RowId::Spine(*id))).collect()
    }

    fn guide_info(&self, i: usize) -> LayerInfo {
        let g = self.ruler.get(i);
        let vertical = g.is_some_and(|g| g.vertical);
        let name = format!(
            "<{}>",
            if g.is_some_and(|g| g.slant().is_some()) {
                tl!("Angled Guide")
            } else if vertical {
                tl!("Vertical Guide")
            } else {
                tl!("Horizontal Guide")
            }
        );
        let mut info = LayerInfo::new(name, LayerKind::Guide);
        let node = g.and_then(|g| g.id).and_then(|id| self.doc.node(id));
        info.visible = node.is_none_or(|n| n.visible);
        info.locks.all = node.is_some_and(|n| n.locked);
        if let Some(layer) = g.and_then(|g| g.layer) {
            info.dimmed = !self.shown(layer) || !info.visible;
            info.color = Some(self.color(layer));
        }
        info.icon = Some(IconId::new(if vertical { VERTICAL_GUIDE_ICON } else { HORIZONTAL_GUIDE_ICON }));
        info.renamable = false;
        info.thumbnail = false;
        info
    }

    fn spine_info(&self, blend: NodeId) -> LayerInfo {
        let mut info = LayerInfo::new(format!("<{}>", tl!("Path")), LayerKind::Spine);
        info.dimmed = !self.shown(blend);
        info.color = Some(self.color(blend));
        info.renamable = false;
        info.thumbnail = false;
        info
    }
}

impl LayerTree for LayerRows {
    type Id = RowId;

    /// The top rows are the layers (only the opacity mask's while one is edited), or in isolation
    /// mode the isolated layer, sublayer, group or object.
    fn children(&self, parent: Option<&RowId>) -> Vec<RowId> {
        #[cfg(test)]
        CHILDREN_CALLS.with(|c| c.set(c.get() + 1));
        match parent {
            None => match self.root {
                Some(root) => vec![RowId::Node(root)],
                None => {
                    let mask_layer = self.doc.mask_edit.map(|m| m.layer);
                    self.doc.layers.iter().rev().filter(|l| mask_layer.is_none_or(|m| m == l.id)).map(|l| RowId::Node(l.id)).collect()
                }
            },
            Some(RowId::Node(id)) => self.doc.node(*id).map(|n| self.rows_in(n)).unwrap_or_default(),
            Some(RowId::Guide(_) | RowId::Spine(_)) => vec![],
        }
    }

    fn parent(&self, id: &RowId) -> Option<RowId> {
        match *id {
            RowId::Node(id) if Some(id) == self.root => None,
            RowId::Node(id) => self.doc.parent_of(id).map(RowId::Node),
            RowId::Guide(i) => self.ruler.get(i).and_then(|g| g.layer).map(RowId::Node),
            RowId::Spine(blend) => Some(RowId::Node(blend)),
        }
    }

    fn is_open(&self, id: &RowId) -> bool {
        matches!(id, RowId::Node(id) if self.open.contains(*id))
    }

    fn sub_rows_open(&self, _: &RowId, _: SubRowGroup) -> bool {
        false
    }

    /// The Label Color submenu ends the menu of a layer or sublayer row only: objects, groups, ruler guides and
    /// spines have no layer color of their own.
    fn label_colors_in_menu(&self, target: &MenuTarget<RowId>) -> bool {
        let Some(LayerRowKey::Layer(RowId::Node(id))) = &target.row else { return false };
        target.part.is_none() && self.doc.node(*id).is_some_and(Node::is_layer)
    }

    /// The display order changes only with what [`LayerRows::order_of`] hashes: a selection change keeps it.
    fn order_revision(&self) -> Option<u64> {
        Some(self.order)
    }

    fn info(&self, id: &RowId) -> LayerInfo {
        match *id {
            RowId::Node(id) => match self.doc.node(id) {
                Some(n) => self.node_info(n),
                None => LayerInfo::new(String::new(), LayerKind::Object),
            },
            RowId::Guide(i) => self.guide_info(i),
            RowId::Spine(blend) => self.spine_info(blend),
        }
    }

    /// The filter's rule, and the app's own: a path made into a guide is a guide to it; the ruler
    /// guide rows stay only with no search and no row state ticked, while Guides is ticked or no
    /// object kind is; a spine is no object of its own and leaves while the filter is on.
    fn listed(&self, id: &RowId, filter: &LayerFilter) -> bool {
        match *id {
            RowId::Node(node) => match self.doc.node(node) {
                Some(n) if matches!(n.kind, NodeKind::Path { guide: true, .. }) => {
                    let mut info = self.node_info(n);
                    info.kind = LayerKind::Guide;
                    filter.shows(&info)
                }
                _ => filter.lists(self, id),
            },
            RowId::Guide(_) => {
                filter.name.trim().is_empty()
                    && filter.states.is_empty()
                    && (filter.objects.is_empty() || filter.objects.contains(&FilterObject::Guides))
            }
            RowId::Spine(_) => false,
        }
    }

    /// The highlighted rows; the selected ruler guides; the spines of the selected blends; with none
    /// of them, the current layer's row, so Delete in the rows never takes the current layer in
    /// place of a selected guide or blend (#10599).
    fn selection(&self) -> LayerSelection<RowId> {
        let mut rows = self.chosen();
        let current = self.current.map(RowId::Node);
        if rows.is_empty() {
            rows.extend(current);
        }
        LayerSelection::new(rows, current, LayerPart::Pixels)
    }

    fn sub_rows(&self, _: &RowId, _: SubRowGroup) -> Option<SubRows> {
        None
    }

    fn properties(&self) -> Option<LayerProperties> {
        None
    }

    fn blend_modes(&self, _: bool, _: &str) -> Vec<Entry<String>> {
        Vec::new()
    }

    /// Rows land in a layer or group that takes them ([`LayerRows::lands_in`]): ruler guides only on
    /// a layer (into a group, on the layer holding it), never at the top level; nothing outside the
    /// isolated art; a spine never moves.
    fn accepts_drop(&self, mv: &ReorderMove<LayerRowKey<RowId>>, _: Mods) -> bool {
        let rows: Vec<RowId> = mv
            .keys
            .iter()
            .filter_map(|key| match key {
                LayerRowKey::Layer(row) => Some(*row),
                _ => None,
            })
            .collect();
        let guides = !rows.is_empty() && rows.iter().all(|r| matches!(r, RowId::Guide(_)));
        let moving: Vec<NodeId> = rows
            .iter()
            .filter_map(|r| match r {
                RowId::Node(id) => Some(*id),
                _ => None,
            })
            .collect();
        if rows.len() != mv.keys.len() || (!guides && moving.len() != rows.len()) {
            return false;
        }
        let objects = !guides && !moving.iter().any(|id| self.doc.node(*id).is_some_and(Node::is_layer));
        match &mv.parent {
            None => self.root.is_none() && !guides,
            Some(LayerRowKey::Layer(RowId::Node(group))) => {
                let into = match self.doc.node(*group) {
                    Some(n) if guides && !n.is_layer() => self.doc.layer_containing(*group),
                    _ => Some(*group),
                };
                into.is_some_and(|into| self.lands_in(into, &moving, objects))
            }
            Some(_) => false,
        }
    }

    /// Only layers lie at the top level: an object or a ruler guide dropped over any part of a top
    /// row goes into that layer. In isolation mode nothing lies beside the isolated art, so a sublayer
    /// dropped there goes into it too. A row inside another dragged row moves with it (`layer.move`
    /// drops it), so only the outermost rows decide.
    fn top_level_takes(&self, rows: &[LayerRowKey<RowId>]) -> bool {
        let node = |key: &LayerRowKey<RowId>| match key {
            LayerRowKey::Layer(RowId::Node(id)) => Some(*id),
            _ => None,
        };
        let dragged: HashSet<NodeId> = rows.iter().filter_map(node).collect();
        let carried =
            |id: NodeId| self.doc.ancestry(id).is_some_and(|a| a.split_last().is_some_and(|(_, above)| above.iter().any(|x| dragged.contains(x))));
        let layer = |key: &LayerRowKey<RowId>| match node(key) {
            Some(id) => carried(id) || self.doc.node(id).is_some_and(Node::is_layer),
            None => false,
        };
        self.root.is_none() && rows.iter().all(layer)
    }
}
