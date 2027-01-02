use super::encoding::{
    Ink, ParaSettings, SpotColor, alignment, average, bind_repeat, direct_fill, direct_stroke, draws_nothing, finite, font_of, holds_as_text,
    in_japanese, invertible, language_id, latin_string, lost_attributes, near_color, own_story, para_settings, plain_line, rotated, segment_point,
    shown_text, tabs_past_story_limit, unit,
};
use super::{
    Affine, AppearanceItem, Arc, BezPath, BlendMode, CharStyle, Cms, Color, ColorMode, Cow, DYNAMIC_TEXT, Document, ELLIPTICAL, FREEFORM, FillLayer,
    FillRule, Gradient, GradientKind, GradientPaint, HEX_LINE, HIDDEN, HIDDEN_LAYER, HIDDEN_SHOWN, HiddenObjects, IMAGE_ALPHA, ImageBlob, JAPANESE,
    LARGE_IMAGE, LAYER_NAME, LIVE, LegacyAiOptions, MAX_IMAGE_PIXELS, MAX_NEST, NAMES, Node, NodeKind, PATTERNS, Paint, ParaStyle, PathData,
    ROTATED_TYPE, Rect, STORY_TABS, STROKES, SUBLAYERS, Shape, StrokeLayer, SubPath, TITLE_AND_COLOR_NAMES, TRANSPARENCY, TYPE, TYPE_ATTRIBUTES,
    TextKind, TextObject, UNDECODED, Vec2, Write, ai_ops, japanese_code, latin, ps, stroke, with_selectors,
};
use super::{
    CONIC, CONIC_WEDGES, DEEP_ART, DEEP_DISTORTED, DIAMOND, GRAPHS, HUE_STOPS, IMAGE_INK, MIDPOINTS, MIXES_PAST_LIMIT, PERCEPTUAL_STOPS, RASTER_FX,
    SERIES_PAINT, SERIES_PATTERNS, SPREAD, SPREAD_CAPPED, STOP_MIXES, TILES_KNOCK_OUT, TYPE_STROKES,
};
use crate::gradient_key::gradient_key;
use crate::gradient_midpoints::{rounds_midpoints, written_midpoints, written_run_colors};
use crate::scene::{PATTERN_TILES, SYMBOLS_LEFT_OUT, TYPE_GRAPHICS, colorized_coverage, joined_page_pieces};
use vectorcraft_doc::PatternDef;
use vectorcraft_doc::open_fills::fills_only_closed;
use vectorcraft_effects::{DashPen, TILES_TOO_DETAILED, TileWork, TileWriter, TypePieces, TypeStrokes, type_as_outlines};

#[cfg(test)]
thread_local! {
    /// How many times [`Writer::coverage`] has worked out an image's coverage on this thread.
    pub(super) static COVERAGE_RUNS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Source alpha scans for consecutive pieces of an opaque colorized image.
    pub(super) static ALPHA_RUNS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Whether [`Numbered::take`] numbers names on this thread by searching the names given so
    /// far, one number at a time, for each number it tries.
    pub(super) static SCANNED_NAMES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether [`Writer::defined`] finds a gradient's definition on this thread by comparing the
    /// gradient with each definition in turn.
    pub(super) static SCANNED_DEFINITIONS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// How many times [`Writer::defined`] has compared two gradients on this thread.
    pub(super) static GRADIENT_COMPARISONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Are gradients `a` and `b` the same?
fn same_gradient(a: &Gradient, b: &Gradient) -> bool {
    #[cfg(test)]
    GRADIENT_COMPARISONS.with(|c| c.set(c.get() + 1));
    a == b
}

/// The families and styles of the runs of `t` that a font only the document carries draws.
fn carried_styles(t: &TextObject) -> Vec<(&str, &str)> {
    let faces = vectorcraft_text::FontDb::global().file_faces(t);
    let carried = t.runs.iter().zip(faces).filter(|(_, face)| face.is_some());
    carried.map(|(r, _)| (r.style.font_family.as_str(), r.style.font_style.as_str())).collect()
}

/// Whether `carried` has the family and style of `st`.
fn carries(carried: &[(&str, &str)], st: &CharStyle) -> bool {
    carried.contains(&(st.font_family.as_str(), st.font_style.as_str()))
}

/// Show the hidden objects in `n`, at any depth.
fn show_members(n: &mut Node) {
    for member in n.children_mut().into_iter().flatten().filter(|member| super::holds(member, &|c| !c.visible)) {
        let member = Arc::make_mut(member);
        member.visible = true;
        show_members(member);
    }
}

/// Whether `n` is a symbol instance, a live object or a distorted image, which is written as its art.
fn written_as_art(n: &Node) -> bool {
    matches!(n.kind, NodeKind::SymbolInstance { .. }) || vectorcraft_doc::live::is_live(n) || n.is_distorted_image()
}

/// Whether `n`, something in it or a type path of these has a visible raster effect.
fn holds_raster_effects(n: &Node) -> bool {
    use std::ops::ControlFlow;
    let has = |n: &Node| {
        vectorcraft_effects::has_raster_effects(n) || n.type_path_shape().is_some_and(|frame| vectorcraft_effects::has_raster_effects(&frame))
    };
    n.try_walk(&mut |n| if has(n) { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }).is_break()
}

/// Whether `n` is or holds a symbol instance, a placed file or a gradient mesh, whose fills and strokes
/// are not in the object: overprint marks reach them only in the art it is written as.
fn paints_from_elsewhere(n: &Node) -> bool {
    use std::ops::ControlFlow;
    let elsewhere = |n: &Node| matches!(n.kind, NodeKind::SymbolInstance { .. } | NodeKind::PlacedDocument(_) | NodeKind::Mesh(_));
    n.try_walk(&mut |n| if elsewhere(n) { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }).is_break()
}

/// Whether `n` has opacity, a blending mode or an enabled opacity mask of its own.
fn has_transparency(n: &Node) -> bool {
    n.opacity < 1.0 || n.blend != BlendMode::Normal || n.extras().mask.as_ref().is_some_and(|m| !m.disabled)
}

/// The type path's own fill and stroke ([`TextObject::type_path_appearance`]) as a text object's
/// frame or path holds them: at most one solid fill below at most one plain solid stroke, each
/// shown at full opacity in Normal mode, without effects. Strokes need a finite, positive width.
/// `Some((None, None))` without drawable rows; `None` when the type path has fills or strokes the
/// frame or path can't hold, or drawable rows on more than one non-empty subpath.
fn type_path_inline(t: &TextObject) -> Option<(Option<&FillLayer>, Option<&StrokeLayer>)> {
    let Some(ap) = t.type_path_appearance() else { return Some((None, None)) };
    // A fill or stroke without paint, or a stroke without a drawable width, draws nothing.
    let items: Vec<&AppearanceItem> =
        ap.items.iter().filter(|i| !i.paint().is_none() && !matches!(i, AppearanceItem::Stroke(s) if !valid_stroke_width(s))).collect();
    let plain = |i: &&AppearanceItem| i.visible() && i.opacity() >= 1.0 && i.blend() == BlendMode::Normal && i.effects().is_empty();
    if !ap.effects.is_empty() || !items.iter().all(plain) {
        return None;
    }
    if items.is_empty() {
        return Some((None, None));
    }
    // The text object's frame or path holds one subpath; paint on more goes to a path of its own.
    let path = match &t.kind {
        TextKind::Point => None,
        TextKind::Area { frame } => Some(frame),
        TextKind::OnPath { path, .. } => Some(path),
    };
    if path.is_some_and(|p| p.subpaths.iter().filter(|sp| !sp.anchors.is_empty()).take(2).count() > 1) {
        return None;
    }
    let solid = |f: &FillLayer| matches!(f.paint, Paint::Solid { .. });
    match items.as_slice() {
        [AppearanceItem::Fill(f)] if solid(f) => Some((Some(f), None)),
        [AppearanceItem::Stroke(s)] if direct_stroke(s) => Some((None, Some(s))),
        [AppearanceItem::Fill(f), AppearanceItem::Stroke(s)] if solid(f) && direct_stroke(s) => Some((Some(f), Some(s))),
        _ => None,
    }
}

/// Whether a stroke has a finite, positive width that can draw ink.
fn valid_stroke_width(s: &StrokeLayer) -> bool {
    s.width > 0.0 && s.width.is_finite()
}

/// How many objects and path points `pieces` hold together.
fn objects_and_points(pieces: &[Node]) -> usize {
    let mut held = 0usize;
    for piece in pieces {
        piece.walk(&mut |n| {
            let points: usize = n.path_data().map_or(0, |path| path.subpaths.iter().map(|sub| sub.anchors.len()).sum());
            held = held.saturating_add(points.saturating_add(1));
        });
    }
    held
}

/// `st` along a path drawn `k` times larger: its width and dashes with it.
fn scaled_stroke(st: &StrokeLayer, k: f64) -> StrokeLayer {
    let mut s = st.clone();
    s.width *= k;
    s.dash.take_if(|d| !d.is_drawn());
    if let Some(dash) = &mut s.dash {
        dash.scale(k);
    }
    s
}

/// Channel value `c` at opacity `a` over white.
fn over(c: u8, a: u8) -> u8 {
    ((u32::from(c) * u32::from(a) + 255 * (255 - u32::from(a)) + 127) / 255) as u8
}

/// Color `c` at opacity `alpha` over the paper as `doc` shows it: a CMYK document puts down that much
/// of the inks the color separates into, and an RGB one mixes the color with white.
fn over_paper(doc: &Document, c: &Color, alpha: u8) -> [u8; 3] {
    if doc.color_mode == ColorMode::Cmyk && (1..255).contains(&alpha) {
        return vectorcraft_doc::inks::shown_rgb8(doc, &c.separated().tinted(f32::from(alpha) / 255.0));
    }
    vectorcraft_doc::inks::shown_rgb8(doc, c).map(|v| over(v, alpha))
}

/// A colorized image's coverage and alpha ([`colorized_coverage`]).
type Coverage = Arc<vectorcraft_doc::DarknessAndAlpha>;

/// A font as the file names it.
pub(super) struct Font {
    /// The PostScript name, in the Japanese form followed by `-` and the encoding ([`JAPANESE`]).
    pub(super) name: String,
    pub(super) truetype: bool,
    /// The Japanese form (§15.4.12), whose strings are in [`JAPANESE`] and not in Windows-1252.
    pub(super) japanese: bool,
}

/// A hidden object kept for the hidden layer ([`Writer::hidden_layer`]), with the state it was found in.
struct HiddenArt {
    node: Node,
    locked: bool,
    /// [`Writer::to_art`] there.
    to_art: Affine,
    /// [`Writer::brush_overprints`] there.
    brush_overprints: bool,
}

pub(super) struct Writer<'a> {
    doc: &'a Document,
    /// Maps the space being drawn in into art space: the document's, a flip and a move, or a pattern
    /// tile's own ([`Self::tiles`]), whose placement can scale, turn or slant it.
    to_art: Affine,
    cms: Arc<Cms>,
    pub(super) body: String,
    /// Gradient definitions, by the name objects use.
    pub(super) gradients: Vec<(String, Gradient)>,
    /// Spot colors used: the name written and the full color.
    pub(super) spots: Vec<(String, SpotColor)>,
    /// The name each spot color (by its swatch's name) is written with ([`Self::spot`]).
    spot_names: std::collections::HashMap<String, String>,
    pub(super) warnings: Vec<String>,
    /// Notes on what the options asked for ([`crate::LegacyAiOutput::setting_notes`]).
    pub(super) setting_notes: Vec<String>,
    /// How the type was written so far.
    pub(super) written_type: vectorcraft_text::WrittenType,
    /// The lock state the last `A` set.
    locked: bool,
    /// Symbols and live objects being written inside one another.
    pub(super) nest: u32,
    /// Objects that the symbol instances written held, together ([`Self::symbol_art`]).
    pub(super) symbol_nodes: u64,
    /// Pattern tiles being written inside one another ([`Self::tiles`]).
    pattern_depth: u32,
    /// What to do with hidden objects.
    hidden: HiddenObjects,
    /// Type as outlines.
    outline_text: bool,
    /// The layer being written's hidden objects for its hidden layer.
    hidden_art: Vec<HiddenArt>,
    /// Writing a layer that is hidden (or the hidden layer of one's hidden objects): hidden objects
    /// are written where they are.
    in_hidden: bool,
    /// The fonts type is set in.
    pub(super) fonts: Vec<Font>,
    /// The Standard Vertical Roman Alignment set by the last `TV`. It lasts into later text objects.
    /// `None` means no `TV` has been written yet.
    roman: Option<bool>,
    /// The operand of the last `Tg` ([`bind_repeat`]), 0 before one (it lasts into later text objects).
    bound: u8,
    /// The paragraph settings the last operators set (they last into later text objects).
    settings: ParaSettings,
    /// The operand of the last `XL` ([`language_id`]), 0 before one (it lasts into later text objects).
    language: usize,
    /// Inside a Kumi block `1 TY` began (Tate-chu-yoko in horizontal type).
    kumi: bool,
    /// The outlines of the clipping groups the art being written is in, in art space.
    clips: Vec<BezPath>,
    /// The image decoded last (`None` when it can't be): the pieces of a warped image, which follow
    /// one another, decode it once.
    last_image: Option<(ImageBlob, Option<Arc<image::DynamicImage>>)>,
    /// Whether [`Self::last_image`] shows through the CMYK profile its file embeds.
    last_embedded: bool,
    /// The coverage of [`Self::last_image`] once a colorized piece of it asked for it (`None` in it
    /// when it can't be worked out), and whether that piece is opaque, so the pieces of a colorized
    /// warped image work it out once.
    last_coverage: Option<(bool, Option<Coverage>)>,
    /// Whether the last decoded source has transparent pixels, once requested.
    last_alpha: Option<bool>,
    /// The images written whole so far, by the address of their data (which each entry keeps).
    whole_images: std::collections::HashMap<usize, Arc<Vec<u8>>>,
    /// Writing a graph's art with its records: a graph inside it is written as its art.
    in_graph: bool,
    /// The document's graph designs, and the definitions of those graphs use, by name.
    designs: crate::ai_graph::Designs<'a>,
    /// Whether graphs drawn with graph designs or series patterns keep their records; off, they are written as their art.
    pub(super) designs_live: bool,
    /// The pattern definitions of the setup, by name: those designs and the patterns of [`Self::series_patterns`].
    pub(super) design_definitions: std::collections::BTreeMap<String, String>,
    /// The pattern paints of the graph being written with its records, whose patterns [`Self::design_definitions`] has.
    series_patterns: Vec<Paint>,
    /// The names of [`Self::gradients`].
    gradient_names: Numbered,
    /// The names spot colors are written with ([`Self::spot`]).
    spot_written: Numbered,
    /// The names of [`Self::spots`].
    spot_set: std::collections::HashSet<String>,
    /// The names of [`Self::fonts`].
    font_set: std::collections::HashSet<String>,
    /// The places in [`Self::gradients`] of the definitions, in order, by their gradient's key
    /// ([`gradient_key`]).
    gradient_index: std::collections::HashMap<u64, Vec<usize>>,
    /// What the tiles of the file's pattern fills may still hold.
    pub(super) tile_work: TileWork,
    /// The gradients whose stops mix a spot ink with process inks, in process colors.
    mixed_ink_ramps: ai_ops::MixedInkRamps,
    /// The brushes that strokes draw with, those of placed files included, once one asks for them.
    brushes: vectorcraft_brush::BrushLookup,
    /// Applies the live effects in the art of those brushes.
    brush_effects: vectorcraft_effects::BrushArtBaker,
    /// How many more objects and path points of brush art the file may hold.
    pub(super) brush_room: usize,
    /// Objects left to look at for the raster effects warning.
    look_left: usize,
    /// The art being written is that of an overprinting brush stroke: the symbols and live objects in it
    /// are marked once they are written as their art ([`Self::mark_expanded`]).
    brush_overprints: bool,
}

impl<'a> Writer<'a> {
    pub(super) fn new(doc: &'a Document, to_art: Affine, o: &LegacyAiOptions) -> Self {
        Self {
            doc,
            to_art,
            cms: vectorcraft_color::cms::active(),
            body: String::new(),
            gradients: vec![],
            spots: vec![],
            spot_names: std::collections::HashMap::new(),
            warnings: vec![],
            setting_notes: vec![],
            written_type: vectorcraft_text::WrittenType::default(),
            locked: false,
            nest: 0,
            symbol_nodes: 0,
            pattern_depth: 0,
            hidden: o.hidden,
            outline_text: o.outline_text,
            hidden_art: vec![],
            in_hidden: false,
            fonts: vec![],
            roman: None,
            bound: 0,
            settings: ParaSettings::default(),
            language: 0,
            kumi: false,
            clips: vec![],
            last_image: None,
            last_embedded: false,
            last_coverage: None,
            last_alpha: None,
            whole_images: std::collections::HashMap::new(),
            in_graph: false,
            designs: crate::ai_graph::Designs::new(doc),
            designs_live: true,
            design_definitions: std::collections::BTreeMap::new(),
            series_patterns: vec![],
            gradient_names: Numbered::default(),
            spot_written: Numbered::default(),
            spot_set: std::collections::HashSet::new(),
            font_set: std::collections::HashSet::new(),
            gradient_index: std::collections::HashMap::new(),
            tile_work: TileWork::default(),
            mixed_ink_ramps: ai_ops::MixedInkRamps::default(),
            brushes: vectorcraft_brush::BrushLookup::default(),
            brush_effects: Default::default(),
            brush_room: vectorcraft_doc::pattern::MAX_TILE_WORK,
            look_left: vectorcraft_effects::MAX_LOOKED_AT,
            brush_overprints: false,
        }
    }

    /// Note `w`, once, about something of the document that the file leaves out or that reaches
    /// it changed. A note about an option goes to [`Self::note_setting`].
    fn warn(&mut self, w: &str) {
        if !self.warnings.iter().any(|x| x == w) {
            self.warnings.push(w.to_string());
        }
    }

    /// Note `w`, once, about hidden objects left out or written visible as an option asks.
    fn note_setting(&mut self, w: &str) {
        if !self.setting_notes.iter().any(|x| x == w) {
            self.setting_notes.push(w.to_string());
        }
    }

    fn line(&mut self, s: &str) {
        self.body.push_str(s);
        self.body.push('\n');
    }

    // ---------- layers and objects ----------

    /// `name` with each character outside Windows-1252 (the encoding names are written in)
    /// replaced by `?`; adds the warning `warning` when it replaces one.
    pub(super) fn latin_name(&mut self, name: &str, warning: &str) -> String {
        let mut lost = false;
        let kept = name
            .chars()
            .map(|c| {
                if latin::encode(c).is_some() {
                    c
                } else {
                    lost = true;
                    '?'
                }
            })
            .collect();
        if lost {
            self.warn(warning);
        }
        kept
    }

    /// A layer's name as a PostScript string in Windows-1252; a character outside it
    /// is written as `?`, with a warning.
    fn layer_name(&mut self, name: &str) -> String {
        latin_string(&self.latin_name(name, LAYER_NAME))
    }

    /// Note spot color `name` (its swatch's name), of full color `full`, as a custom
    /// color of the document, and give the name it is written with. Its characters outside
    /// Windows-1252 are written as `?` (with a warning), and it is numbered when another spot color
    /// is already written with that name; the name is the same each time.
    fn spot(&mut self, name: &str, full: SpotColor) -> String {
        let written = match self.spot_names.get(name) {
            Some(w) => w.clone(),
            None => {
                let base = self.latin_name(name, TITLE_AND_COLOR_NAMES);
                let written = self.spot_written.take(base);
                self.spot_names.insert(name.to_string(), written.clone());
                written
            }
        };
        if !self.spot_set.contains(&written) {
            self.spot_set.insert(written.clone());
            self.spots.push((written.clone(), full));
        }
        written
    }

    /// The name spot color `name` (its swatch's name) is written with, once [`Self::spot`] has
    /// noted it.
    pub(super) fn spot_name<'n>(&'n self, name: &'n str) -> &'n str {
        self.spot_names.get(name).map_or(name, String::as_str)
    }

    /// A top-level layer. False when it isn't a layer.
    pub(super) fn layer(&mut self, n: &Node) -> bool {
        let NodeKind::Layer { color, template, printable, children, clip, preview, dim_images, dim_all_art } = &n.kind else { return false };
        if *template && *dim_all_art {
            self.warn("A template layer's Dim All Art setting isn't saved in this older .ai format.");
        }
        let (index, [r, g, b]) = ai_ops::layer_color(*color);
        let flag = |b: bool| u8::from(b);
        let name = self.layer_name(n.name.as_deref().unwrap_or("Layer"));
        // A template layer doesn't print and shows dimmed.
        let _ = writeln!(
            self.body,
            "%AI5_BeginLayer\n{} {} {} {} {} 0 {index} {r} {g} {b} Lb\n{} Ln",
            flag(n.visible),
            flag(*preview),
            flag(!n.locked),
            flag(*printable && !*template),
            flag(dim_images.is_some() || *template),
            name,
        );
        self.locked = false;
        self.line("0 A");
        self.in_hidden = !n.visible;
        // Ruler guides are kept in the document's native copy only. A layer at opacity 0 draws
        // none of its art, so none of it is written.
        let art: Vec<Arc<Node>> = match n.opacity > 0.0 {
            true => children.iter().filter(|c| !c.is_ruler_guide()).cloned().collect(),
            false => vec![],
        };
        let start = self.body.len();
        self.contents(&art, *clip, false);
        if n.opacity > 0.0 && self.body[start..].lines().any(|line| !matches!(line, "0 A" | "1 A")) {
            self.note_raster_effects(n);
        }
        self.warn_layer_transparency(n, start);
        self.in_hidden = false;
        self.line("LB\n%AI5_EndLayer--");
        true
    }

    /// The hidden layer of top-level layer `n`'s hidden objects, just above it (named after it,
    /// with its colour, lock and printing). False when it has none.
    pub(super) fn hidden_layer(&mut self, n: &Node) -> bool {
        if self.hidden_art.is_empty() {
            return false;
        }
        let art = std::mem::take(&mut self.hidden_art);
        let NodeKind::Layer { color, template, printable, .. } = &n.kind else { return false };
        let (index, [r, g, b]) = ai_ops::layer_color(*color);
        let name = format!("{} (hidden)", n.name.as_deref().unwrap_or("Layer"));
        let name = self.layer_name(&name);
        let _ = writeln!(
            self.body,
            "%AI5_BeginLayer\n0 1 {} {} {} 0 {index} {r} {g} {b} Lb\n{} Ln",
            u8::from(!n.locked),
            u8::from(*printable && !*template),
            u8::from(*template),
            name,
        );
        self.locked = false;
        self.line("0 A");
        self.in_hidden = true;
        let to_art = self.to_art;
        let start = self.body.len();
        for hidden in &art {
            self.to_art = hidden.to_art;
            self.brush_overprints = hidden.brush_overprints;
            self.node(&hidden.node, hidden.locked);
        }
        self.brush_overprints = false;
        self.warn_layer_transparency(n, start);
        self.to_art = to_art;
        self.in_hidden = false;
        self.line("LB\n%AI5_EndLayer--");
        true
    }

    /// Warn when a transparent layer writes art beyond lock state changes.
    fn warn_layer_transparency(&mut self, n: &Node, start: usize) {
        if has_transparency(n) && self.body[start..].lines().any(|line| !matches!(line, "0 A" | "1 A")) {
            self.warn(TRANSPARENCY);
        }
    }

    /// A container's members, the clipping path clipping the others when `clip`; `locked`: the container is.
    fn contents(&mut self, children: &[Arc<Node>], clip: bool, locked: bool) {
        if clip {
            self.clip_group(children, locked);
        } else {
            for c in joined_page_pieces(children).iter() {
                self.node(c, locked);
            }
        }
    }

    /// Set the lock state of the objects that follow.
    fn lock(&mut self, locked: bool) {
        if locked != self.locked {
            self.locked = locked;
            self.line(if locked { "1 A" } else { "0 A" });
        }
    }

    /// Warn when `n` or a fill or stroke of it has a raster effect that draws something: the file holds
    /// `n` without it. The effects of the document's own objects are images by then where they fit, but
    /// those in the art of live objects are not.
    pub(super) fn note_raster_effects(&mut self, n: &Node) {
        // Asked until the first warning: it can take the art of brushes.
        if !self.warnings.iter().any(|w| w == RASTER_FX) && self.has_raster_effects(n) {
            self.warn(RASTER_FX);
        }
    }

    /// Does `n`, its type path, or its live object art have a raster effect that draws something?
    /// The expansion of `n` leaves out the effects of the live objects in it.
    fn has_raster_effects(&mut self, n: &Node) -> bool {
        let (doc, left) = (self.doc, &mut self.look_left);
        let mut art = |path: Option<&BezPath>, st: &StrokeLayer, left: &mut usize| self.brushes.art_along(doc, path, st, left);
        // Whether the art of `n` draws is looked at only when it matters.
        let own = vectorcraft_effects::raster_effects_draw(doc, n, true, left, &mut art) && {
            // The writer includes the art of template layers, and hidden objects where they are to show.
            let shows_hidden = self.hidden == HiddenObjects::Visible;
            let mut written;
            let drawn_art = if n.is_template() || (shows_hidden && super::holds(n, &|c| !c.visible)) {
                written = n.clone();
                if let NodeKind::Layer { template, .. } = &mut written.kind {
                    *template = false;
                }
                if shows_hidden {
                    show_members(&mut written);
                }
                &written
            } else {
                n
            };
            let drawn = vectorcraft_effects::art_draws(doc, drawn_art, false, left, &mut art);
            vectorcraft_effects::raster_effects_draw(doc, n, drawn, left, &mut art)
        };
        own || n.type_path_shape().is_some_and(|frame| self.has_raster_effects(&frame))
            || (vectorcraft_doc::live::is_live(n) && (self.members_have_raster_effects(n) || self.steps_have_raster_effects(n)))
    }

    /// [`Self::has_raster_effects`] for the art in `n`, part of a live object. Art that isn't written is
    /// passed over.
    fn members_have_raster_effects(&mut self, n: &Node) -> bool {
        let hidden = self.in_hidden || !matches!(self.hidden, HiddenObjects::Omit);
        n.children().into_iter().flatten().any(|c| (c.visible || hidden) && self.member_has_raster_effects(c))
    }

    /// [`Self::has_raster_effects`] for `n`, art of a live object, and what is in it.
    fn member_has_raster_effects(&mut self, n: &Node) -> bool {
        n.opacity > 0.0
            && (self.has_raster_effects(n)
                || (matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) && self.members_have_raster_effects(n)))
    }

    /// [`Self::has_raster_effects`] for the steps of `n`, when it is a blend: they are drawn also between
    /// keys that are hidden or at 0% opacity, with the effects of those keys.
    fn steps_have_raster_effects(&mut self, n: &Node) -> bool {
        let NodeKind::Blend { children: keys, spec } = &n.kind else { return false };
        // Steps are made only when a key can give them such an effect.
        if !keys.iter().any(|key| holds_raster_effects(key)) {
            return false;
        }
        let mut left = self.look_left;
        let found = vectorcraft_effects::any_blend_step(keys, spec, &mut left, &mut |step, left| {
            self.look_left = *left;
            let found = self.member_has_raster_effects(step);
            *left = self.look_left;
            found
        });
        self.look_left = left;
        found
    }

    /// One object (inside a container locked when `locked`).
    fn node(&mut self, n: &Node, locked: bool) {
        // Ruler guides are kept in the document's native copy only.
        if n.is_ruler_guide() {
            return;
        }
        // An object at opacity 0 draws nothing; the format has no opacity, so writing it would paint it.
        if n.opacity.is_nan() || n.opacity <= 0.0 {
            return;
        }
        // A hidden sublayer with nothing in it leaves nothing out and needs no hidden layer.
        if !n.visible && n.is_layer() && n.children().is_none_or(|c| c.is_empty()) {
            return;
        }
        if !n.visible && !self.in_hidden {
            match self.hidden {
                HiddenObjects::Omit => {
                    self.note_setting(HIDDEN);
                    return;
                }
                HiddenObjects::Layer => {
                    self.warn(HIDDEN_LAYER);
                    self.hidden_art.push(HiddenArt {
                        node: n.clone(),
                        locked: locked || n.locked,
                        to_art: self.to_art,
                        brush_overprints: self.brush_overprints,
                    });
                    return;
                }
                HiddenObjects::Visible => self.note_setting(HIDDEN_SHOWN),
            }
        }
        if has_transparency(n) {
            self.warn(TRANSPARENCY);
        }
        self.note_raster_effects(n);
        if n.name.as_deref().is_some_and(|s| !s.is_empty()) && !n.is_layer() {
            self.warn(NAMES);
        }
        // A graph on the layers keeps its data and settings when its records read back whole. The
        // records hold its widths at the size it is stored at, so a graph in a tile that isn't
        // drawn at that size is written as its art.
        let stored_size = self.to_art.as_coeffs().iter().zip([1.0, 0.0, 0.0, -1.0]).all(|(v, stored)| (v - stored).abs() < 1e-9);
        let graph = match n.extras().graph.is_some() {
            true if self.nest == 0 && !self.in_graph && stored_size => self.graph_records(n),
            _ => None,
        };
        if n.extras().graph.is_some() && graph.is_none() {
            self.warn(GRAPHS);
        }
        let locked = locked || n.locked;
        match &n.kind {
            NodeKind::Layer { children, clip, .. } => {
                self.warn(SUBLAYERS);
                self.group(children, *clip, locked);
            }
            NodeKind::Group { children, clip } => match &graph {
                Some(records) => self.graph(children, locked, records),
                None => self.group(children, *clip, locked),
            },
            NodeKind::Path { path, rule, guide, .. } => {
                self.lock(locked);
                if *guide {
                    self.guide(path);
                } else {
                    self.shape(n, path, *rule);
                }
            }
            NodeKind::Compound { children, rule } => {
                self.lock(locked);
                let mut subpaths = vec![];
                for p in children.iter().filter_map(|c| c.path_data()) {
                    subpaths.extend(p.subpaths.iter().cloned());
                }
                self.shape(n, &PathData::new(subpaths), *rule);
            }
            NodeKind::Text(t) => {
                self.lock(locked);
                self.text(n, t);
            }
            // A distorted image too deep for its pieces is written at the placement nearest its
            // corners.
            NodeKind::Image(im) if !n.is_distorted_image() || self.nest >= MAX_NEST => {
                self.lock(locked);
                let shown = self.doc.shown_image(n, im);
                let blob = self.doc.image_blob(&shown);
                // A colorize color the renderer draws the image in.
                let colorize =
                    n.extras().colorize.as_deref().filter(|p| matches!(p, Paint::Solid { .. }) && blob.is_some_and(ImageBlob::takes_colorize));
                let xf = match vectorcraft_doc::image_quad::nearest_affine(n) {
                    Some(near) => {
                        self.warn(DEEP_DISTORTED);
                        near
                    }
                    None => im.xf,
                };
                let embedded = vectorcraft_render::shows_embedded_profile(self.doc, n);
                self.image(blob, embedded, im.width, im.height, xf, colorize.map(|p| (p, n.colorize_overprints(), n.colorize_opaque())));
            }
            NodeKind::SymbolInstance { symbol, xf } => {
                self.warn(LIVE);
                if let Some(mut art) = self.symbol_art(n, symbol, *xf) {
                    art.visible = true;
                    self.mark_expanded(n, &mut art);
                    self.nest += 1;
                    self.node(&art, locked);
                    self.nest -= 1;
                }
            }
            NodeKind::Blend { .. }
            | NodeKind::Envelope { .. }
            | NodeKind::Mesh(_)
            | NodeKind::Repeat(_)
            | NodeKind::PlacedDocument(_)
            | NodeKind::Intertwine { .. }
            | NodeKind::Image(_) => {
                self.warn(LIVE);
                if self.nest < MAX_NEST {
                    let hidden = self.in_hidden || !matches!(self.hidden, HiddenObjects::Omit);
                    let written = vectorcraft_effects::WrittenArt { hidden, clear: false, masks: false, nested: true };
                    let (mut g, undistorted) = vectorcraft_effects::expand_finding_undistorted(self.doc, n, written, || self.live_art(n));
                    if undistorted {
                        self.warn(vectorcraft_effects::REPEATER_UNDISTORTED);
                    }
                    self.mark_expanded(n, &mut g);
                    self.nest += 1;
                    if let Some(children) = g.children() {
                        // The group of a Repeater that clips its copies is the clipping group itself.
                        self.group(children, g.clips(), locked);
                    }
                    self.nest -= 1;
                } else {
                    self.warn(DEEP_ART);
                }
            }
            // Ruler guides are kept in the document's native copy only.
            NodeKind::RulerGuide { .. } => {}
        }
    }

    /// The art of `n`, an instance of `symbol` placed by `xf`, within the objects that the symbol
    /// instances of the file may hold together ([`vectorcraft_doc::MAX_SYMBOL_NODES`]). `None`, with a
    /// warning, past that and past [`MAX_NEST`]. An instance that does not fit takes nothing from what
    /// the later ones have left.
    fn symbol_art(&mut self, n: &Node, symbol: &str, xf: Affine) -> Option<Node> {
        let doc = self.doc;
        if self.symbol_nodes >= vectorcraft_doc::MAX_SYMBOL_NODES {
            self.warn(SYMBOLS_LEFT_OUT);
            return None;
        }
        let sym = doc.symbols.iter().find(|s| s.name == symbol)?;
        if self.nest >= MAX_NEST {
            self.warn(DEEP_ART);
            return None;
        }
        let art = vectorcraft_doc::symbol_overrides::instance_art(&sym.art, n);
        let most = doc.symbol_slice_map(symbol, xf).map_or_else(|| art.count_with_masks() as u64, |m| m.most_placed(&art, doc));
        let placed = vectorcraft_doc::charge_symbol_art(&mut self.symbol_nodes, most, || {
            let placed = doc.place_symbol_art(symbol, &art, xf);
            let count = placed.as_ref().map_or(0, |a| a.count_with_masks() as u64);
            (placed, count)
        });
        if placed.is_none() {
            self.warn(SYMBOLS_LEFT_OUT);
        }
        placed.flatten()
    }

    /// Make `art`, which `n` is written as, overprint where `n` is in the art of an overprinting brush
    /// stroke ([`Self::brush_overprints`]) and is or holds a symbol, placed file or mesh
    /// ([`paints_from_elsewhere`]). Other live objects are made from art that is marked already, and the
    /// pattern tiles they bend stay as they are. Tiles bent in a live object that holds one of those can't
    /// be told from its art and overprint with it, as all of a brush's art does in EPS files.
    fn mark_expanded(&self, n: &Node, art: &mut Node) {
        if self.brush_overprints && paints_from_elsewhere(n) {
            vectorcraft_brush::mark_brush_overprints(art);
        }
    }

    /// The art that live object or distorted image `n` is written as, with the fills and strokes of
    /// the groups in it as paths ([`vectorcraft_effects::expand_painted`]).
    fn live_art(&mut self, n: &Node) -> Node {
        let expand = || vectorcraft_effects::expand_live_deep_placed(self.doc, n, self.to_art);
        let (art, painted) = vectorcraft_effects::expand_painted(self.doc, expand);
        if !painted {
            self.warn(vectorcraft_effects::GROUP_PAINT_LEFT_OUT);
        }
        art
    }

    /// A group (`u` … `U`), or a clipping group (`q` … `Q`).
    fn group(&mut self, children: &[Arc<Node>], clip: bool, locked: bool) {
        if children.is_empty() {
            return;
        }
        self.lock(locked);
        if clip {
            self.clip_group(children, locked);
        } else {
            self.line("u");
            self.contents(children, false, locked);
            self.lock(locked);
            self.line("U");
        }
    }

    /// The records of graph `n`, with the definitions of the graph designs and series patterns it uses made
    /// ([`crate::ai_graph::definition`]). `None` when it is written as its art.
    fn graph_records(&mut self, n: &Node) -> Option<crate::ai_graph::Records> {
        // These files don't say that the document is in CMYK.
        let mut records = crate::ai_graph::records(n, self.to_art, false, &mut self.designs, None)?;
        if !records.labels_as_text(n, &|_, t| !self.outline_text && own_story(self.doc, t).1) {
            self.designs.give_back(&records);
            return None;
        }
        records.paint_axes(|p| {
            let body = std::mem::take(&mut self.body);
            self.color(p, true);
            std::mem::replace(&mut self.body, body)
        });
        records.style_labels(|st| {
            let body = std::mem::take(&mut self.body);
            self.color(&st.fill, false);
            (std::mem::replace(&mut self.body, body), super::font_line(st))
        });
        records.paint_series(|p, stroke| {
            let body = std::mem::take(&mut self.body);
            self.series_color(p, stroke);
            std::mem::replace(&mut self.body, body)
        });
        let Some(made) = self.design_texts(&records) else {
            self.designs.give_back(&records);
            return None;
        };
        self.design_definitions.extend(made);
        if !records.patterns.is_empty() {
            self.warn(SERIES_PATTERNS);
        }
        if records.paint_left_out {
            self.warn(SERIES_PAINT);
        }
        if records.gradient_anchoring_changes {
            self.warn(crate::ai_graph::SERIES_GRADIENT_ANCHORING);
        }
        Some(records)
    }

    /// The definitions of the graph designs and series patterns of `records` that have none yet, by name;
    /// `None` when one can't be made or would be past the count the reader reads, or they are off
    /// ([`Self::designs_live`]).
    fn design_texts(&mut self, records: &crate::ai_graph::Records) -> Option<std::collections::BTreeMap<String, String>> {
        let patterns = records.patterns.iter().filter_map(|p| match p {
            Paint::Pattern { pattern, .. } => Some((pattern, true)),
            _ => None,
        });
        let mut made = std::collections::BTreeMap::new();
        for (name, pattern) in records.designs.iter().map(|name| (name, false)).chain(patterns) {
            self.designs_live.then_some(())?;
            if self.design_definitions.contains_key(name) || made.contains_key(name) {
                continue;
            }
            let art = if pattern { self.designs.pattern(name) } else { self.designs.art(name) }?;
            let text = crate::ai_graph::definition(name, &art, false, |p, stroke| {
                let body = std::mem::take(&mut self.body);
                self.color(p, stroke);
                std::mem::replace(&mut self.body, body)
            })?;
            made.insert(name.clone(), text);
            // The reader reads no pattern definition past its limit.
            (self.design_definitions.len() + made.len() <= crate::import::MAX_PATTERNS).then_some(())?;
        }
        Some(made)
    }

    /// A graph's group (`u` … `U`) between its records (§17): `%_Gs` and its functional records
    /// before it, `%_GS` after it, and each series' group followed by its `Go` tag.
    fn graph(&mut self, children: &[Arc<Node>], locked: bool, records: &crate::ai_graph::Records) {
        self.lock(locked);
        self.body.push_str(&records.head);
        self.line("u");
        self.in_graph = true;
        self.series_patterns.clone_from(&records.patterns);
        for c in children {
            self.node(c, locked);
            if let Some(tag) = records.tags.get(&c.id) {
                self.line(tag);
            }
        }
        self.in_graph = false;
        self.series_patterns.clear();
        self.lock(locked);
        self.line("U");
        self.line(crate::ai_graph::END);
    }

    /// A clipping group: its clipping path's outline clips the other members (`h W n`). The clipping
    /// path's fills paint behind the art, inside the clip, and its strokes over it, outside.
    fn clip_group(&mut self, children: &[Arc<Node>], locked: bool) {
        let Some((clip, rest)) = vectorcraft_doc::split_clipping_path(children) else { return };
        let paint = clip.clip_paint();
        if let Some(background) = &paint.background {
            self.node(background, locked);
        }
        // Nothing to clip by hides the clipped art.
        let Some((outline, rule)) = vectorcraft_effects::clip_outline(clip) else { return };
        // So does an outline without points, as that of type without characters.
        if outline.elements().is_empty() {
            if let Some(stroke) = &paint.stroke {
                self.node(stroke, locked);
            }
            return;
        }
        self.lock(locked);
        self.line("q");
        let path = PathData::from_bezpath(&outline);
        self.fill_rule(rule);
        let several = path.subpaths.len() > 1;
        if several {
            self.line("*u");
        }
        for sp in path.subpaths.iter().filter(|sp| !sp.anchors.is_empty()) {
            self.mask(sp);
        }
        if several {
            self.line("*U");
        }
        self.clips.push(self.to_art * outline);
        if let Some(fill) = &paint.fill {
            self.node(fill, locked);
        }
        for c in rest {
            self.node(c, locked);
        }
        self.clips.pop();
        self.lock(locked);
        self.line("Q");
        if let Some(stroke) = &paint.stroke {
            self.node(stroke, locked);
        }
    }

    // ---------- paths ----------

    /// A clipping path (§5.6.2): its points, `h` (closed) or `H`, `W`, then painted with nothing.
    fn mask(&mut self, sp: &SubPath) {
        self.subpath(sp);
        self.line(if sp.closed { "h\nW\nn" } else { "H\nW\nN" });
    }

    /// A guide ([`ai_ops::guide`]).
    fn guide(&mut self, path: &PathData) {
        ai_ops::guide(&mut self.body, self.to_art, path, false);
    }

    /// A path's fills and strokes: one object with one fill and a plain stroke over it where it
    /// can be, else a group of an object for each (in paint order). Fills and strokes at opacity 0
    /// draw nothing and are left out, as are strokes without a finite, positive width.
    fn shape(&mut self, n: &Node, path: &PathData, rule: FillRule) {
        if path.is_empty() {
            return;
        }
        let items: Vec<&AppearanceItem> = n
            .appearance
            .items
            .iter()
            .filter(|i| match i {
                AppearanceItem::Fill(f) => f.visible && !f.paint.is_none() && f.opacity > 0.0,
                AppearanceItem::Stroke(s) => s.visible && !s.paint.is_none() && s.opacity > 0.0 && valid_stroke_width(s),
            })
            .collect();
        for i in &items {
            if i.opacity() < 1.0 || i.blend() != BlendMode::Normal {
                self.warn(TRANSPARENCY);
            }
        }
        if items.iter().any(|i| fills_only_closed(i)) {
            return self.shape_in_parts(path, rule, &items);
        }
        match items.as_slice() {
            [] => self.path_object(path, rule, None, None),
            [AppearanceItem::Fill(f)] if self.direct_fill(&f.paint) => self.path_object(path, rule, Some(f), None),
            [AppearanceItem::Stroke(s)] if self.direct_stroke(s) => self.path_object(path, rule, None, Some(s)),
            [AppearanceItem::Fill(f), AppearanceItem::Stroke(s)] if self.direct_fill(&f.paint) && self.direct_stroke(s) => {
                self.path_object(path, rule, Some(f), Some(s))
            }
            [one] => self.item(path, rule, one),
            items => {
                self.line("u");
                for i in items {
                    self.item(path, rule, i);
                }
                self.line("U");
            }
        }
    }

    /// Can `p` paint a path object's fill ([`direct_fill`]) here: also a pattern of the graph being written?
    fn direct_fill(&self, p: &Paint) -> bool {
        direct_fill(p) || self.series_patterns.contains(p)
    }

    /// The fills and strokes `items` of a path with open and closed subpaths, each as an object of its
    /// own: a fill that paints only the closed ones ([`fills_only_closed`]) on those alone. The open
    /// ones are a path that nothing paints where no other fill or stroke has them.
    fn shape_in_parts(&mut self, path: &PathData, rule: FillRule, items: &[&AppearanceItem]) {
        let (closed, open): (Vec<SubPath>, Vec<SubPath>) = path.subpaths.iter().cloned().partition(|sp| sp.closed);
        let closed = PathData::new(closed);
        self.line("u");
        if !open.is_empty() && items.iter().all(|i| fills_only_closed(i)) {
            self.path_object(&PathData::new(open), rule, None, None);
        }
        for i in items {
            // A fill can hold the subpaths it paints, as the effects of the object made them.
            let held = match i {
                AppearanceItem::Fill(f) => f.part.as_ref().map(|p| &p.path),
                AppearanceItem::Stroke(_) => None,
            };
            let painted = if fills_only_closed(i) { held.unwrap_or(&closed) } else { path };
            if !painted.is_empty() {
                self.item(painted, rule, i);
            }
        }
        self.line("U");
    }

    /// Can stroke `s` be written as the stroke of a path object ([`direct_stroke`]) here: also in a pattern of the
    /// graph being written? Not in a tile that is stretched or slanted, which no line of one width draws.
    fn direct_stroke(&self, s: &StrokeLayer) -> bool {
        let patterned = || ai_ops::plain_stroke(s) && self.series_patterns.contains(&s.paint);
        (direct_stroke(s) || patterned()) && stroke::placed_width_scale(self.to_art).is_some()
    }

    /// The type path's own fill and stroke as text object `t`'s ([`type_path_inline`]) here:
    /// `None` too when its stroke isn't a [`Self::direct_stroke`].
    fn type_path_inline<'t>(&self, t: &'t TextObject) -> Option<(Option<&'t FillLayer>, Option<&'t StrokeLayer>)> {
        type_path_inline(t).filter(|(_, s)| s.is_none_or(|s| self.direct_stroke(s)))
    }

    /// Stroke `s` of `path` as a group of the art its brush draws. False, with nothing written, when
    /// its library has no such brush, inside too many symbols and live objects for all of the art, and when
    /// the art has more than the file has room for ([`Self::brush_room`]). The symbols and live objects in it
    /// count as the art they are written as, and so do the live effects.
    fn brush_art(&mut self, path: &PathData, s: &StrokeLayer) -> bool {
        if self.brush_room == 0 || s.brush.is_none() || self.nest >= MAX_NEST {
            return false;
        }
        let Some((brush, s)) = self.brushes.resolved_stroke(self.doc, s) else { return false };
        // The budget includes one extra unit so the writer detects when the art exceeds the limit.
        let mut left = self.brush_room.saturating_add(1);
        let pieces = vectorcraft_brush::stroke_pieces_within(self.doc, &brush, &path.to_bezpath(), &s, &mut left);
        // Brushes with their own art count pieces as they generate them.
        if !brush.has_art() {
            left = left.saturating_sub(objects_and_points(&pieces));
        }
        if left == 0 {
            return false;
        }
        // Art that there is no room for takes nothing off what the effects in other strokes' art may make.
        let measured = self.brush_effects.measure(self.doc, pieces.clone());
        left = left.saturating_sub(objects_and_points(&measured).saturating_sub(objects_and_points(&pieces)));
        if left == 0 {
            return false;
        }
        let measured: Vec<Arc<Node>> = measured.into_iter().map(Arc::new).collect();
        let Some(room) = self.room_after_expanding(&measured, left - 1) else { return false };
        drop(measured);
        self.brush_room = room;
        let mut pieces = self.brush_effects.bake(self.doc, pieces);
        let overprints = s.overprint && s.blend == BlendMode::Normal;
        if overprints {
            pieces.iter_mut().for_each(vectorcraft_brush::mark_brush_overprints);
        }
        let pieces: Vec<Arc<Node>> = pieces.into_iter().map(Arc::new).collect();
        let outer = std::mem::replace(&mut self.brush_overprints, overprints);
        self.nest += 1;
        self.group(&pieces, false, self.locked);
        self.nest -= 1;
        self.brush_overprints = outer;
        true
    }

    /// What [`Self::brush_room`] is once a stroke's `pieces` are written, with `left` after the pieces as
    /// they are: less where they hold symbols or live objects, which are written as their art. `None` when
    /// that art has more than there is room for, or when some of it would be left out for being too deep.
    fn room_after_expanding(&self, pieces: &[Arc<Node>], left: usize) -> Option<usize> {
        let mut expands = false;
        pieces.iter().for_each(|piece| piece.walk(&mut |n| expands |= written_as_art(n)));
        if !expands {
            return Some(left);
        }
        let mut seen = std::collections::HashSet::new();
        if !pieces.iter().all(|piece| self.nests_whole(piece, (self.nest + 1, false), &mut seen)) {
            return None;
        }
        // One tile of the pieces has the size of their art.
        let def = PatternDef::new("Brush art", pieces.to_vec());
        let mut work = TileWork::with_limit(self.brush_room);
        self.reserve_tiles(&mut work, &def, self.to_art, 1).then(|| work.left().min(left))
    }

    /// Whether all of the art that [`Self::node`] writes of `n`, inside `nest` symbols and live objects, is
    /// within [`MAX_NEST`]. In a live object (`live`), the live objects are written with it, no deeper.
    /// `seen` holds the symbols looked at, by name, each with how deep its art is.
    fn nests_whole<'d>(&'d self, n: &'d Node, (nest, live): (u32, bool), seen: &mut std::collections::HashSet<(&'d str, u32)>) -> bool {
        if n.opacity.is_nan() || n.opacity <= 0.0 {
            return true;
        }
        let instance = if let NodeKind::SymbolInstance { symbol, .. } = &n.kind { Some(symbol) } else { None };
        let expands = instance.is_some() || (!live && written_as_art(n));
        if expands && nest >= MAX_NEST {
            return false;
        }
        let inside = nest + u32::from(expands);
        if let Some(symbol) = instance {
            let Some(sym) = self.doc.symbols.iter().find(|s| &s.name == symbol) else { return true };
            // Art seen at this depth already was within the limit, or the search would have ended.
            return !seen.insert((sym.name.as_str(), inside)) || self.nests_whole(&sym.art, (inside, false), seen);
        }
        let hidden = self.in_hidden || !matches!(self.hidden, HiddenObjects::Omit);
        n.children().into_iter().flatten().filter(|c| hidden || c.visible).all(|c| self.nests_whole(c, (inside, live || expands), seen))
    }

    /// One fill or stroke of a path as an object of its own, a brushed stroke as its brush's art
    /// ([`Self::brush_art`]).
    fn item(&mut self, path: &PathData, rule: FillRule, item: &AppearanceItem) {
        match item {
            AppearanceItem::Fill(f) => self.fill_object(path, rule, f),
            AppearanceItem::Stroke(s) if self.direct_stroke(s) => self.path_object(path, rule, None, Some(s)),
            AppearanceItem::Stroke(s) if self.brush_art(path, s) => {}
            AppearanceItem::Stroke(s) => {
                self.warn(STROKES);
                let outline = stroke::outline_region_placed(path, rule, s, self.to_art);
                let fill = FillLayer { overprint: s.overprint, blend: s.blend, ..FillLayer::new(s.paint.clone()) };
                self.fill_object(&outline, FillRule::NonZero, &fill);
            }
        }
    }

    /// A fill as an object of its own: patterns as their tiles clipped to the path. One that isn't
    /// found fills the path gray, and one that needs more tiles than a fill places, or whose tiles the
    /// file has no room for ([`Self::tiles_fit`]), fills it with one paint of its art.
    fn fill_object(&mut self, path: &PathData, rule: FillRule, f: &FillLayer) {
        if self.direct_fill(&f.paint) {
            return self.path_object(path, rule, Some(f), None);
        }
        if let Paint::Gradient(g) = &f.paint
            && g.gradient.kind == GradientKind::Conic
        {
            return self.conic_object(path, rule, f, g);
        }
        if let Paint::Gradient(g) = &f.paint
            && g.gradient.kind == GradientKind::Diamond
        {
            return self.diamond_object(path, rule, f, g);
        }
        let Paint::Pattern { pattern, xf } = &f.paint else {
            // A freeform gradient: its average colour.
            if matches!(&f.paint, Paint::Gradient(g) if g.contour().is_some()) {
                self.warn("editable contour gradients are replaced with a flat color");
            } else {
                self.warn(FREEFORM);
            }
            let color = match &f.paint {
                Paint::Gradient(g) => average(&g.gradient),
                _ => Color::gray(0.5),
            };
            let flat = FillLayer { paint: Paint::solid(color), ..f.clone() };
            return self.path_object(path, rule, Some(&flat), None);
        };
        self.warn(PATTERNS);
        let doc = self.doc;
        let Some(def) = doc.pattern(pattern) else {
            let flat = FillLayer { paint: Paint::solid(Color::gray(0.5)), ..f.clone() };
            return self.path_object(path, rule, Some(&flat), None);
        };
        let area = path.to_bezpath().bounding_box();
        let nested = def.nests_too_deep(*xf, self.pattern_depth);
        let offsets = if nested { vec![] } else { def.offsets_placed(*xf, area) };
        let flat = if nested {
            Some(vectorcraft_doc::pattern::NESTED_WARNING)
        } else if offsets.is_empty() && def.exceeds_tile_limit(*xf, area) {
            Some(PATTERN_TILES)
        } else {
            (!self.tiles_fit(def, *xf, offsets.len())).then_some(TILES_TOO_DETAILED)
        };
        if let Some(warning) = flat {
            let found = def.stand_in_paint(false, &|st| self.brushes.stroke(doc, st).is_some());
            let vectorcraft_doc::StandIn { paint, overprint, blend, opacity, .. } =
                found.unwrap_or_else(|| vectorcraft_doc::StandIn::plain(Paint::solid(Color::gray(0.5))));
            if !paint.is_none() {
                self.warn(warning);
                if opacity < 1.0 || blend != BlendMode::Normal {
                    self.warn(TRANSPARENCY);
                }
                self.path_object(path, rule, Some(&FillLayer { paint, overprint: f.overprint || overprint, ..f.clone() }), None);
            }
            return;
        }
        self.line("q");
        self.fill_rule(rule);
        let several = path.subpaths.len() > 1;
        if several {
            self.line("*u");
        }
        for sp in path.subpaths.iter().filter(|sp| !sp.anchors.is_empty()) {
            self.mask(sp);
        }
        if several {
            self.line("*U");
        }
        let locked = self.locked;
        self.tiles((f, def), *xf, &offsets, locked);
        self.lock(locked);
        self.line("Q");
    }

    /// Whether the file has room for `count` tiles of `def`, placed by `paint_xf`
    /// ([`TileWork::reserve_typed`]). A brushed stroke counts as its pieces ([`Self::brush_art`]).
    /// Every other stroke in a tile that is stretched or slanted ([`Self::direct_stroke`]) is written as
    /// its outline, and so is one whose dashes a file can't list ([`ai_ops::dash_fits`]). So is type
    /// that a text object can't hold ([`Self::text`]), with its characters' strokes made for the size
    /// they are drawn at ([`Self::run_art`]).
    fn tiles_fit(&mut self, def: &PatternDef, paint_xf: Affine, count: usize) -> bool {
        let mut work = std::mem::take(&mut self.tile_work);
        let fits = self.reserve_tiles(&mut work, def, self.to_art * paint_xf, count);
        self.tile_work = work;
        fits
    }

    /// Whether `work` has room for `count` tiles of `def` drawn under `placed` ([`Self::tiles_fit`]), which
    /// are then taken off it.
    fn reserve_tiles(&self, work: &mut TileWork, def: &PatternDef, placed: Affine, count: usize) -> bool {
        let writer = TileWriter {
            guides: true,
            stroke_outlines: stroke::placed_width_scale(placed).is_none(),
            dash_pen: Some(DashPen::Repeating(ai_ops::DASH_LIST)),
            hidden: self.in_hidden || !matches!(self.hidden, HiddenObjects::Omit),
            type_outlines: self.outline_text,
            type_strokes: TypeStrokes::Outlined,
            conic_wedges: CONIC_WEDGES,
            diamond_quadrants: true,
            inline_depth: vectorcraft_doc::MAX_INLINE_DEPTH,
            ..TileWriter::default()
        }
        .drawn_under(placed);
        let doc = self.doc;
        let (brushes, effects) = (&self.brushes, &self.brush_effects);
        let mut brush_art = |path: Option<&BezPath>, st: &StrokeLayer, left: &mut usize| {
            let ((brush, st), path) = (brushes.resolved_stroke(doc, st)?, path?);
            let pieces = vectorcraft_brush::stroke_pieces_within(doc, &brush, path, &st, left);
            // Pieces that already hold too much are measured as they are.
            Some(if *left == 0 { pieces } else { effects.measure(doc, pieces) })
        };
        work.reserve_typed(doc, def, count, writer, &mut brush_art, &mut |n, t| {
            if own_story(doc, t).1 { n.type_path_shape().map(TypePieces::from) } else { type_as_outlines(n, t, writer.type_strokes) }
        })
    }

    /// Write the tiles of fill `f` with the pattern `def`, placed by `paint_xf`, at `offsets`
    /// ([`PatternDef::offsets_covering`]). Each is written in the space its art is stored in, as the canvas
    /// draws it: its strokes, dashes, brush art and symbols take the pattern's scale with it. The tiles of
    /// an overprinting fill, one in the art of an overprinting brush stroke too, overprint what is below
    /// it, but not one another ([`vectorcraft_doc::tile_overprint::printed_tile`]).
    fn tiles(&mut self, (f, def): (&FillLayer, &PatternDef), paint_xf: Affine, offsets: &[Vec2], locked: bool) {
        let to_art = self.to_art;
        let brush_overprints = std::mem::take(&mut self.brush_overprints);
        let art = def.art.iter().map(|a| (**a).clone()).collect();
        let (art, knocks_out) = vectorcraft_doc::tile_overprint::printed_tile(f, def, art);
        if knocks_out {
            self.warn(TILES_KNOCK_OUT);
        }
        self.pattern_depth += 1;
        for &o in offsets {
            self.to_art = to_art * paint_xf * def.instance_xf(o);
            for n in &art {
                self.node(n, locked);
            }
        }
        self.pattern_depth -= 1;
        self.brush_overprints = brush_overprints;
        self.to_art = to_art;
    }

    /// A conic gradient fill (the format has no conic gradient) as [`CONIC_WEDGES`] solid wedges
    /// about its center clipped to `path` (filled by `rule`), each running on to the seam under
    /// the next ([`vectorcraft_color::GradientGeom::conic_wedges`]), in the colors the canvas shows,
    /// with two spot inks side by side printed over each other.
    fn conic_object(&mut self, path: &PathData, rule: FillRule, f: &FillLayer, g: &GradientPaint) {
        self.warn(CONIC);
        if g.gradient.stops.iter().any(|s| s.opacity < 1.0) {
            self.warn(TRANSPARENCY);
        }
        let area = path.to_bezpath().bounding_box();
        let wedges = g.resolve(area).conic_wedges(area, g.gradient.conic_wedge_count(CONIC_WEDGES), true);
        let spread = g.gradient.spreader();
        self.line("q");
        self.fill_rule(rule);
        let several = path.subpaths.len() > 1;
        if several {
            self.line("*u");
        }
        for sp in path.subpaths.iter().filter(|sp| !sp.anchors.is_empty()) {
            self.mask(sp);
        }
        if several {
            self.line("*U");
        }
        let shown = vectorcraft_doc::inks::shown_gradient_paint(self.doc, g);
        let sample = shown.gradient.sampler_keep_model();
        for (pts, t) in wedges {
            let (color, _) = sample(spread(t) as f32);
            let wedge = FillLayer { paint: Paint::solid(color), ..f.clone() };
            self.path_object(&PathData::single(SubPath::polyline(&pts, true)), FillRule::NonZero, Some(&wedge), None);
        }
        self.line("Q");
    }

    /// A diamond gradient fill (the format has no diamond gradient) as four linear gradients
    /// clipped to `path` (filled by `rule`), one for each quadrant of its frame and equal to the
    /// diamond there, each running on under the next
    /// ([`vectorcraft_color::GradientGeom::diamond_quadrants`]). A diamond without an extent is its
    /// last stop.
    fn diamond_object(&mut self, path: &PathData, rule: FillRule, f: &FillLayer, g: &GradientPaint) {
        let area = path.to_bezpath().bounding_box();
        let Some(quadrants) = g.resolve(area).diamond_quadrants(area) else {
            let color = g.gradient.stops.last().map_or(Color::gray(0.5), |s| s.color);
            let flat = FillLayer { paint: Paint::solid(color), ..f.clone() };
            return self.path_object(path, rule, Some(&flat), None);
        };
        self.warn(DIAMOND);
        self.line("q");
        self.fill_rule(rule);
        let several = path.subpaths.len() > 1;
        if several {
            self.line("*u");
        }
        for sp in path.subpaths.iter().filter(|sp| !sp.anchors.is_empty()) {
            self.mask(sp);
        }
        if several {
            self.line("*U");
        }
        let gradient = Gradient { kind: GradientKind::Linear, ..g.gradient.clone() };
        for (pts, geom) in quadrants {
            // Not named after the swatch: the definition is a linear gradient, not the swatch's.
            let linear = GradientPaint { gradient: gradient.clone(), geom: Some(geom), swatch: None, ..g.clone() };
            let quadrant = FillLayer { paint: Paint::Gradient(Box::new(linear)), ..f.clone() };
            self.path_object(&PathData::single(SubPath::polyline(&pts, true)), FillRule::NonZero, Some(&quadrant), None);
        }
        self.line("Q");
    }

    /// A path object painted with `fill` (a colour, a linear or radial gradient or a pattern of the
    /// graph being written) and `stroke` (a plain line of a colour or such a pattern) over it; several
    /// subpaths make a compound path.
    fn path_object(&mut self, path: &PathData, rule: FillRule, fill: Option<&FillLayer>, stroke: Option<&StrokeLayer>) {
        let subpaths: Vec<&SubPath> = path.subpaths.iter().filter(|sp| !sp.anchors.is_empty()).collect();
        if subpaths.is_empty() {
            return;
        }
        let gradient = match fill.map(|f| &f.paint) {
            Some(Paint::Gradient(g)) => Some(self.gradient(g, path.to_bezpath().bounding_box())),
            _ => None,
        };
        if let Some(f) = fill {
            let paint = match &f.paint {
                // The colour under the gradient: its first stop's.
                Paint::Gradient(g) => g.gradient.stops.first().map_or(Paint::None, |s| Paint::solid(s.color)),
                p => p.clone(),
            };
            self.series_color(&paint, false);
            self.line(if f.overprint { "1 O" } else { "0 O" });
        }
        if let Some(s) = stroke {
            self.series_color(&s.paint, true);
            self.line(if s.overprint { "1 R" } else { "0 R" });
            self.placed_line_style(s);
        }
        self.fill_rule(rule);
        let op = match (fill.is_some(), stroke.is_some()) {
            (true, true) => 'b',
            (true, false) => 'f',
            (false, true) => 's',
            (false, false) => 'n',
        };
        let several = subpaths.len() > 1;
        if several {
            self.line("*u");
        }
        for sp in subpaths {
            self.subpath(sp);
            if let Some(g) = &gradient {
                // The gradient fills between `Bb` and `BB`, whose flag strokes the path too (§3.5.3).
                self.body.push_str(g);
                self.line(if sp.closed { "f" } else { "F" });
                self.line(match (stroke.is_some(), sp.closed) {
                    (false, _) => "0 BB",
                    (true, false) => "1 BB",
                    (true, true) => "2 BB",
                });
            } else {
                self.line(&if sp.closed { op.to_string() } else { op.to_ascii_uppercase().to_string() });
            }
        }
        if several {
            self.line("*U");
        }
    }

    /// `rule` as `XR` (1: even-odd).
    fn fill_rule(&mut self, rule: FillRule) {
        self.line(if rule == FillRule::EvenOdd { "1 XR" } else { "0 XR" });
    }

    /// One subpath's points, in art space ([`ai_ops::subpath`]).
    fn subpath(&mut self, sp: &SubPath) {
        ai_ops::subpath(&mut self.body, self.to_art, sp);
    }

    /// The width, cap, join, miter limit and dashes of the stroke of a path whose points are
    /// written in art space: at the size the tile around it is drawn at.
    fn placed_line_style(&mut self, st: &StrokeLayer) {
        match stroke::placed_width_scale(self.to_art) {
            Some(k) if (k - 1.0).abs() > 1e-9 => self.line_style(&scaled_stroke(st, k)),
            _ => self.line_style(st),
        }
    }

    /// The stroke's width, cap, join, miter limit and dashes ([`ai_ops::line_style`]) as `st` has
    /// them. Dashes too short to draw are left out, and the line is solid as on the canvas.
    fn line_style(&mut self, st: &StrokeLayer) {
        ai_ops::line_style(&mut self.body, &scaled_stroke(st, 1.0));
    }

    // ---------- colour ----------

    /// How `p` (a solid paint) is written. Another paint is written as a color, never black: a
    /// gradient with stops as their average color, any other paint as a middle gray.
    pub(super) fn ink(&self, p: &Paint) -> Ink {
        let Paint::Solid { color, swatch, tint } = p else {
            return self.ink(&Paint::solid(near_color(p)));
        };
        let doc = self.doc;
        let intent = self.cms.settings().intent;
        if let Some(name) = swatch
            && let Some(sw) = doc.swatch(name).filter(|s| s.spot)
            && let Some(full) = sw.paint.color()
        {
            let full = doc.linked_color(full, true);
            // In an RGB document, a color that a plain fill writes in RGB is an RGB custom color.
            let full = match self.ink(&Paint::solid(full)) {
                Ink::Rgb(cmyk, rgb) if doc.color_mode == ColorMode::Rgb => SpotColor { cmyk, rgb: Some(rgb) },
                _ => SpotColor { cmyk: self.cms.to_cmyk(&full, intent).map(unit), rgb: None },
            };
            return Ink::Spot { full, name: name.clone(), tint: unit(*tint) };
        }
        match *color {
            // Grey is ink coverage; the format's grey is lightness.
            Color::Gray { k } => Ink::Gray(unit(1.0 - k)),
            Color::Cmyk { c, m, y, k } => Ink::Cmyk([c, m, y, k].map(unit)),
            // The CMYK equivalent of the RGB values as written.
            Color::Rgb { r, g, b } => Ink::Rgb(self.cms.to_cmyk(&ai_ops::as_written(*color), intent).map(unit), [r, g, b].map(unit)),
            Color::Lab { .. } => Ink::Rgb(self.cms.to_cmyk(color, intent).map(unit), ai_ops::rgb_values(*color)),
        }
    }

    /// Set the fill (or with `stroke`, the stroke) to `p`: a solid paint ([`Self::color`]), or a pattern the file
    /// defines ([`ai_ops::pattern_paint`]) after a color of it, which a PostScript device paints with.
    fn series_color(&mut self, p: &Paint, stroke: bool) {
        let doc = self.doc;
        let defined = match p {
            Paint::Pattern { pattern, xf } => doc.pattern(pattern).map(|def| (pattern, *xf, def)),
            _ => None,
        };
        let Some((name, xf, def)) = defined else { return self.color(p, stroke) };
        let stand_in = def.stand_in_paint(false, &|_| false).map(|found| found.paint);
        self.color(&stand_in.filter(|p| matches!(p, Paint::Solid { .. })).unwrap_or(Paint::solid(Color::gray(0.5))), stroke);
        let placed = self.to_art * crate::ai_graph::pattern_placement(def, xf);
        self.body.push_str(&ai_ops::pattern_paint(name, placed, stroke));
    }

    /// Set the fill (or with `stroke`, the stroke) colour to solid paint `p`.
    fn color(&mut self, p: &Paint, stroke: bool) {
        let ink = match self.ink(p) {
            Ink::Spot { full, name, tint } => Ink::Spot { name: self.spot(&name, full), full, tint },
            ink => ink,
        };
        let op = |fill: &'static str, line: &'static str| if stroke { line } else { fill };
        let s = &mut self.body;
        match ink {
            Ink::Gray(v) => {
                ps::push_num(s, f64::from(v));
                let _ = writeln!(s, " {}", op("g", "G"));
            }
            Ink::Cmyk(c) => {
                ps::push_nums(s, &c.map(f64::from));
                let _ = writeln!(s, "{}", op("k", "K"));
            }
            Ink::Rgb(_, rgb) => {
                ps::push_nums(s, &rgb.map(f64::from));
                let _ = writeln!(s, "{}", op("Xa", "XA"));
            }
            Ink::Spot { full, name, tint } => {
                match full.rgb {
                    Some(rgb) => ps::push_nums(s, &rgb.map(f64::from)),
                    None => ps::push_nums(s, &full.cmyk.map(f64::from)),
                }
                let _ = write!(s, "{} ", latin_string(&name));
                // The format's tint is how much lighter than the full colour (0: full).
                ps::push_num(s, f64::from(1.0 - tint));
                // `Xx` has the type of the custom color after its tint (1: RGB).
                let _ = writeln!(s, " {}", if full.rgb.is_some() { op("1 Xx", "1 XX") } else { op("x", "X") });
            }
        }
    }

    // ---------- gradients ----------

    /// The definition gradient `g` uses (defined once for each distinct gradient), and its
    /// instance on a path of bounds `bounds`: `Bb`, a radial's highlight `x y angle fraction Bh`
    /// (its distance a fraction of the radius, at most 1, §3.5.5; `0 0 0 0 Bh` at the center,
    /// §3.5.6), `1 (name) x y angle length 1 0 0 1 0 0 Bg`.
    fn gradient(&mut self, g: &GradientPaint, bounds: Rect) -> String {
        // A gradient mixed by the Perceptual method or around the hue wheel (the format's
        // gradients mix their stops' colors directly): the stops on its curve, in process colors,
        // no more than the reader reads, in a definition of its own.
        if !g.gradient.method.is_classic() {
            self.warn(if g.gradient.method.is_hue() { HUE_STOPS } else { PERCEPTUAL_STOPS });
            let curve = g.gradient.as_classic_curve();
            let gradient = if curve.is_spread() { curve } else { curve.fitted(crate::import::MAX_GRADIENT_STOPS).into_owned() };
            let p = GradientPaint { gradient, swatch: None, ..g.clone() };
            return self.gradient(&p, bounds);
        }
        // Midpoints off center drawn with straight mixes: stops of their own.
        if let std::borrow::Cow::Owned(gradient) = written_midpoints(&g.gradient, self.doc, false) {
            return self.gradient(&GradientPaint { gradient, ..g.clone() }, bounds);
        }
        // A gradient that repeats or reflects (the format's gradients pad past their ends): its
        // stops repeated as many times as `bounds` needs, in a definition of its own, no more
        // stops than the reader reads.
        if let Some(padded) = g.gradient.padded_in(&g.resolve(bounds), bounds, crate::import::MAX_GRADIENT_STOPS, written_run_colors(self.doc, false))
        {
            self.warn(if padded.capped { SPREAD_CAPPED } else { SPREAD });
            let geom = padded.geom;
            let p = GradientPaint { gradient: padded.gradient, geom: Some(geom), angle: geom.angle_deg(), swatch: None, ..g.clone() };
            return self.gradient(&p, bounds);
        }
        // One whose levels over `bounds` are not finite (a vector of no length): its stops
        // repeated along the vector, padding past it.
        if g.gradient.is_spread() {
            self.warn(SPREAD_CAPPED);
            let p = GradientPaint {
                gradient: g.gradient.unrolled_in(crate::import::MAX_GRADIENT_STOPS, written_run_colors(self.doc, false)).into_owned(),
                swatch: None,
                ..g.clone()
            };
            return self.gradient(&p, bounds);
        }
        // One with stops that mix a spot ink with process inks: those stops in process colors, which
        // then may take a midpoint as a stop of its own.
        if let Some((gradient, left_out)) = self.mixed_ink_ramps.get(self.doc, &g.gradient) {
            self.warn(STOP_MIXES);
            if left_out {
                self.warn(MIXES_PAST_LIMIT);
            }
            let p = GradientPaint { gradient, ..g.clone() };
            return self.gradient(&p, bounds);
        }
        if rounds_midpoints(&g.gradient) {
            self.warn(MIDPOINTS);
        }
        let name = self.define(&g.gradient, g.swatch.as_deref());
        for stop in &g.gradient.stops {
            if stop.opacity < 1.0 {
                self.warn(TRANSPARENCY);
            }
            if let Some(sw) = &stop.swatch {
                // Spot colours in stops are custom colours too.
                let p = Paint::Solid { color: stop.color, swatch: Some(sw.clone()), tint: stop.tint };
                if let Ink::Spot { full, name, .. } = self.ink(&p) {
                    self.spot(&name, full);
                }
            }
        }
        // In a tile that is stretched or slanted, a linear gradient's vector stays across its bands.
        let (geom, placed) = match stroke::placed_width_scale(self.to_art) {
            Some(_) => (g.resolve(bounds), self.to_art),
            None => {
                let mut geom = g.resolve(bounds);
                geom.transform(self.to_art, g.gradient.kind);
                (geom, Affine::IDENTITY)
            }
        };
        let (start, end) = (placed * geom.start, placed * geom.end);
        let d = end - start;
        let (angle, length) = (d.y.atan2(d.x).to_degrees(), d.hypot());
        // The matrix is relative to the origin of a canvas whose size the specification doesn't
        // give (§3.5.4), so it stays the identity: an elliptical radial is written circular.
        if g.gradient.kind == GradientKind::Radial && (geom.aspect - 1.0).abs() > 1e-6 {
            self.warn(ELLIPTICAL);
        }
        let mut s = String::from("Bb\n");
        if g.gradient.kind == GradientKind::Radial {
            // Every radial instance has a highlight (§3.5.5), `0 0 0 0 Bh` at the center (§3.5.6).
            // It lies within the gradient's circle: one past the radius is written on it.
            let off: Vec2 = geom.focal.map_or(Vec2::ZERO, |f| placed * f - start);
            let fraction = if off.hypot() > 1e-9 && length > 1e-9 { off.hypot() / length } else { 0.0 };
            let (off, angle) = if fraction > 0.0 { (off / fraction.max(1.0), off.y.atan2(off.x).to_degrees()) } else { (Vec2::ZERO, 0.0) };
            ps::push_nums(&mut s, &[off.x, off.y, angle, fraction.min(1.0)]);
            s.push_str("Bh\n");
        }
        s.push_str("1 ");
        s.push_str(&latin_string(&name));
        s.push(' ');
        ps::push_nums(&mut s, &[start.x, start.y, angle, length]);
        s.push_str("1 0 0 1 0 0 Bg\n");
        s
    }

    /// The name of the definition of `g` (its swatch's name when it has one, with each character
    /// outside Windows-1252 written as `?` and a warning), defined the first time.
    fn define(&mut self, g: &Gradient, swatch: Option<&str>) -> String {
        let key = gradient_key(g);
        if let Some((name, _)) = self.defined(g, key).and_then(|i| self.gradients.get(i)) {
            return name.clone();
        }
        let base = self.latin_name(swatch.filter(|s| !s.is_empty()).unwrap_or("Gradient"), TITLE_AND_COLOR_NAMES);
        let name = self.gradient_names.take(base);
        self.gradient_index.entry(key).or_default().push(self.gradients.len());
        self.gradients.push((name.clone(), g.clone()));
        name
    }

    /// The place in [`Self::gradients`] of the first definition of `g`, whose key is `key`.
    fn defined(&self, g: &Gradient, key: u64) -> Option<usize> {
        #[cfg(test)]
        if SCANNED_DEFINITIONS.with(std::cell::Cell::get) {
            return self.gradients.iter().position(|(_, d)| same_gradient(d, g));
        }
        self.gradient_index.get(&key)?.iter().copied().find(|i| self.gradients.get(*i).is_some_and(|(_, d)| same_gradient(d, g)))
    }

    // ---------- type ----------

    /// Type: a text object when the format can hold it as text, else its outlines (type with
    /// rotated characters among them, which keeps their rotation). The node supplies the type
    /// path and excludes its paint when the text is attached to perspective. A frame of threaded type is
    /// written in a text object as a story of its own ([`own_story`]). Its outlines are those of the frame.
    fn text(&mut self, n: &Node, t: &TextObject) {
        // Type too small for that in its own space is written in a tile whose placement enlarges it to
        // a scale that the four decimals of a text object's matrix hold.
        let enlarged = || t.xf.inverse().is_finite() && (self.to_art * t.xf).determinant().abs() > 1e-7;
        if !(invertible(t.xf) || enlarged()) {
            return;
        }
        // Written as text or as outlines, the type keeps its drawn sizes and word spacing but not the
        // setting.
        if t.dynamic_text && !matches!(t.kind, TextKind::Point) {
            self.warn(DYNAMIC_TEXT);
        }
        let (own, as_text) = if self.outline_text { (Cow::Borrowed(t), false) } else { own_story(self.doc, t) };
        let own: &TextObject = &own;
        // The type path's own fills and strokes, behind the characters: painted on the text
        // object's frame or path when it holds them there, else as a path object of their own.
        let frame = n.type_path_shape();
        if let Some(shape) = &frame
            && !(as_text && self.type_path_inline(t).is_some())
            && let NodeKind::Path { path, rule, .. } = &shape.kind
        {
            let locked = self.locked;
            let baked = vectorcraft_effects::bake_appearance(Some(self.doc), shape);
            if let Some(baked) = baked {
                self.node(&baked, locked);
            } else {
                self.shape(shape, path, *rule);
            }
        }
        if !self.outline_text {
            if as_text {
                let carried = carried_styles(own);
                self.written_type.note_live(vectorcraft_text::FontDb::global(), own, &|st| carries(&carried, st));
                return self.text_object(own, frame.is_some());
            }
            if !holds_as_text(own) {
                self.warn(TYPE);
            }
            if rotated(t) {
                self.warn(ROTATED_TYPE);
            }
        }
        self.outlines(n, t);
    }

    /// A text object (§15): `type To`, the text path (`a b c d tx ty startPt Tp`, an area's frame
    /// or the path type runs along, `TP`), then each run's style and characters, `TO`. The matrix
    /// takes text space (y up, the first baseline's start for point type) to art space; the frame
    /// and path are in art space, as the specification's examples have them (§15.5). Type that
    /// Shrink Text to Fit or Dynamic Text scales is written in the styles it draws in, fitted at
    /// the sizes the Character panel shows; then a run whose font size measures a height other
    /// than the em box is written at the em size it is drawn at
    /// ([`vectorcraft_text::FontDb::font_heights_resolved`]). Area type with Block on is written with
    /// the word spacing it is drawn with ([`ai_ops::block_spaced`]).
    /// `paint_path` permits inline frame paint only when the node has a drawable type path.
    fn text_object(&mut self, t: &TextObject, paint_path: bool) {
        let t = &*ai_ops::block_spaced(t);
        if lost_attributes(t) {
            self.warn(TYPE_ATTRIBUTES);
        }
        if tabs_past_story_limit(t) {
            self.warn(STORY_TABS);
        }
        let fitted = vectorcraft_text::drawn(t);
        let resolved = vectorcraft_text::FontDb::global().font_heights_resolved(&fitted);
        let t = &*resolved;
        let m = self.to_art * t.xf * Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, 0.0]);
        let (kind, path, start) = match &t.kind {
            TextKind::Point => (0, None, 0.0),
            TextKind::Area { frame } => (1, frame.subpaths.iter().find(|sp| !sp.anchors.is_empty()).cloned(), 0.0),
            TextKind::OnPath { path, .. } => {
                let sp = path.subpaths.iter().find(|sp| !sp.anchors.is_empty()).cloned();
                let fraction = t.kind.path_span().map_or(0.0, |(s, _)| s);
                let start = sp
                    .as_ref()
                    .map_or(0.0, |sp| segment_point(&PathData::new(vec![sp.clone()]).transformed(self.to_art * t.xf).to_bezpath(), fraction));
                (2, sp, start)
            }
        };
        let _ = writeln!(self.body, "{kind} To");
        let [a, b, c, d, e, f] = m.as_coeffs();
        ps::push_nums(&mut self.body, &[a, b, c, d, e, f, start]);
        self.line("Tp");
        if let Some(sp) = path {
            // The type path's own fill and stroke paint the frame or path (`F`, `S` or `B`).
            let (fill, stroke) = if paint_path { self.type_path_inline(t).unwrap_or((None, None)) } else { (None, None) };
            if let Some(f) = fill {
                self.color(&f.paint, false);
                self.line(if f.overprint { "1 O" } else { "0 O" });
            }
            if let Some(s) = stroke {
                self.color(&s.paint, true);
                self.line(if s.overprint { "1 R" } else { "0 R" });
                self.placed_line_style(s);
            }
            self.line("0 XR");
            let placed = SubPath::new(sp.anchors.iter().map(|a| a.transform(t.xf)).collect(), sp.closed);
            self.subpath(&placed);
            let op = match (fill.is_some(), stroke.is_some()) {
                (true, true) => "b",
                (true, false) => "f",
                (false, true) => "s",
                (false, false) => "n",
            };
            self.line(&if sp.closed { op.to_string() } else { op.to_ascii_uppercase() });
        }
        self.line("TP");
        // Empty runs never reach char_style. A run with a paragraph break does.
        let needs_initial_roman = self.roman.is_none() && t.runs.iter().any(|run| run.style.standard_vertical_roman && !run.text.is_empty());
        let mut para = 0usize;
        let mut para_start = true;
        // The attributes of the paragraph written last: paragraphs may share them.
        let mut last: Option<&ParaStyle> = None;
        // No character of the current line (a paragraph's first, or one after U+2028) has been written.
        let mut line_start = true;
        for run in &t.runs {
            let text = shown_text(run);
            let run_japanese = in_japanese(&text);
            let font = font_of(&run.style);
            let mut pieces = text.split('\n').peekable();
            while let Some(piece) = pieces.next() {
                let ends_paragraph = pieces.peek().is_some();
                if piece.is_empty() && !ends_paragraph {
                    continue;
                }
                if para_start {
                    let p = t.para_at(para);
                    self.paragraph(p, last.replace(p));
                    para_start = false;
                }
                self.char_style(&run.style, t.para_at(para), &font, run_japanese, needs_initial_roman);
                // Whether the font the last `Tf` set is the Japanese form.
                let mut japanese = run_japanese;
                // Manual kerning after each character (0 included, which differs from automatic
                // kerning), a soft hyphen as a discretionary hyphen (§15.4.10.1).
                let kerning = run.style.kerning;
                let mut bytes = vec![];
                for (c, selector) in with_selectors(piece) {
                    // The space before a line's first character, kerning before it (§15.4.6.1).
                    if line_start && run.style.kerning_before != 0.0 {
                        self.text_string(&mut bytes);
                        self.kern(run.style.kerning_before);
                    }
                    line_start = c == '\u{2028}';
                    if c == '\u{ad}' {
                        self.text_string(&mut bytes);
                        self.line("T+");
                        if let Some(k) = kerning {
                            self.kern(k);
                        }
                        continue;
                    }
                    // In a run with Japanese characters, those its encoding lacks (é, €) are set in
                    // the font's Windows-1252 form.
                    let in_encoding = if run_japanese { japanese_code(c, selector) } else { None };
                    // A forced line break is the byte 0x03, inside its paragraph.
                    let forced = (c == '\u{2028}').then_some(3);
                    let Some(code) = in_encoding.or(forced).or_else(|| latin::encode(c).map(u16::from)) else { continue };
                    if japanese != in_encoding.is_some() {
                        self.text_string(&mut bytes);
                        japanese = !japanese;
                        self.font(&run.style, &font, japanese);
                    }
                    let [high, low] = code.to_be_bytes();
                    if high != 0 {
                        bytes.push(high);
                    }
                    bytes.push(low);
                    // As after a paragraph return, a `Tk` after the break is the space before the next line.
                    if let Some(k) = kerning.filter(|_| forced.is_none()) {
                        self.text_string(&mut bytes);
                        self.kern(k);
                    }
                }
                if ends_paragraph {
                    bytes.push(b'\r');
                    para += 1;
                    para_start = true;
                    line_start = true;
                }
                self.text_string(&mut bytes);
            }
        }
        // An empty last paragraph has no characters: its attributes, and the space before it (`Tl`)
        // with the style of the paragraph break it follows, are written before the end.
        if para_start
            && para > 0
            && let Some(run) = t.runs.iter().rfind(|r| !r.text.is_empty())
        {
            let p = t.para_at(para);
            self.paragraph(p, last);
            self.char_style(&run.style, p, &font_of(&run.style), in_japanese(&shown_text(run)), needs_initial_roman);
        }
        if self.kumi {
            self.line("0 TY");
            self.kumi = false;
        }
        self.line("TO");
    }

    /// `bytes` as a string of characters, `(…) Tx`, when there are any; `bytes` is left empty.
    fn text_string(&mut self, bytes: &mut Vec<u8>) {
        if !bytes.is_empty() {
            self.body.push_str(&ps::bytes(bytes));
            self.line(" Tx");
            bytes.clear();
        }
    }

    /// Manual kerning of `k` 1/1000 em between the characters before and after it: `0 k Tk`.
    fn kern(&mut self, k: f64) {
        self.body.push_str("0 ");
        ps::push_num(&mut self.body, finite(k, 0.0));
        self.line(" Tk");
    }

    /// A paragraph's attributes: alignment `Ta` ([`alignment`]) and indents `Ti` (first line's, left,
    /// right); then `Tg` ([`bind_repeat`]) where binding punctuation or the repeat character changes, and the
    /// operators of the other settings that change ([`Self::lasting_settings`]). `last`: the attributes
    /// of the paragraph before it in its text object, the same reference when the two share them.
    fn paragraph(&mut self, p: &ParaStyle, last: Option<&ParaStyle>) {
        let _ = writeln!(self.body, "{} Ta", alignment(p));
        ps::push_nums(&mut self.body, &[p.first_line_indent, p.left_indent, p.right_indent]);
        self.line("Ti");
        let bound = bind_repeat(p);
        if bound != self.bound {
            self.bound = bound;
            let _ = writeln!(self.body, "{bound} Tg");
        }
        if last.is_none_or(|last| !std::ptr::eq(last, p)) {
            self.lasting_settings(p);
        }
    }

    /// The operators of paragraph `p`'s settings ([`para_settings`]) that differ from the last ones
    /// written: `TC`, `TW`, `Tq`, `Th` and a tab definition, `36 n Xb`, `0 0 type position Xe` for each
    /// of its `n` stops and `XB`. One without stops brings the default stops back.
    fn lasting_settings(&mut self, p: &ParaStyle) {
        let (new, _) = para_settings(p);
        let (s, old) = (&mut self.body, &self.settings);
        if new.letter_spacing != old.letter_spacing {
            ps::push_nums(s, &new.letter_spacing);
            s.push_str("TC\n");
        }
        if new.word_spacing != old.word_spacing {
            ps::push_nums(s, &new.word_spacing);
            s.push_str("TW\n");
        }
        if new.roman_hanging != old.roman_hanging {
            s.push_str(if new.roman_hanging { "1 Tq\n" } else { "0 Tq\n" });
        }
        if new.hyphenation != old.hyphenation {
            let [on, limited, first, last, most] = new.hyphenation;
            let _ = writeln!(s, "{on} {limited} {first} {last} {most} Th");
        }
        if new.tabs != old.tabs {
            let _ = writeln!(s, "36 {} Xb", new.tabs.len());
            for (kind, position) in &new.tabs {
                let _ = writeln!(s, "0 0 {kind} {} Xe", ps::num(*position));
            }
            s.push_str("XB\n");
        }
        self.settings = new;
    }

    /// The font `font` of style `st` ([`font_of`]) with its size, ascent and descent, `Tf`: in its
    /// Japanese form (`name-83pv-RKSJ-H`, §15.4.12) when `japanese`, else in Windows-1252.
    fn font(&mut self, st: &CharStyle, font: &(String, bool, f64, f64), japanese: bool) {
        let (mut name, truetype, ascent, descent) = font.clone();
        if japanese {
            let _ = write!(name, "-{JAPANESE}");
        }
        let size = finite(st.size, 12.0);
        let _ = write!(self.body, "/_{name} ");
        ps::push_nums(&mut self.body, &[size, ascent * size, descent * size]);
        self.line("Tf");
        if self.font_set.insert(name.clone()) {
            self.fonts.push(Font { name, truetype, japanese });
        }
    }

    /// A run's character attributes and paint style: `Tr`, its fill and stroke, `Tf`, `Ts`, `Tz`,
    /// `Tt`, `TA`, and the leading with the space before its paragraph, `Tl`; then `TV`, `TY` and
    /// `XL` where Standard Vertical Roman Alignment, Tate-chu-yoko or the language changes (a language
    /// without a number is written as the default one). A text object with the alignment mark on
    /// some characters also writes `1 TV` before characters without it that come first.
    /// When `japanese` is true, `font` ([`font_of`]) is set in its Japanese form. A fill or stroke at
    /// opacity 0 draws nothing and is left out.
    fn char_style(&mut self, st: &CharStyle, p: &ParaStyle, font: &(String, bool, f64, f64), japanese: bool, needs_initial_roman: bool) {
        let fill = !st.fill.is_none() && st.fill_opacity > 0.0;
        let stroke = st.has_stroke() && st.stroke_opacity > 0.0;
        let render = match (fill, stroke) {
            (true, false) => 0,
            (false, true) => 1,
            (true, true) => 2,
            (false, false) => 3,
        };
        let _ = writeln!(self.body, "{render} Tr");
        if fill {
            self.color(&st.fill, false);
            self.line(if st.overprint_fill { "1 O" } else { "0 O" });
        }
        if stroke {
            self.color(&st.stroke, true);
            self.line(if st.overprint_stroke { "1 R" } else { "0 R" });
            self.line_style(&st.stroke_layer());
        }
        self.font(st, font, japanese);
        let size = finite(st.size, 12.0);
        ps::push_num(&mut self.body, finite(st.baseline_shift, 0.0));
        self.line(" Ts");
        ps::push_nums(&mut self.body, &[finite(st.h_scale, 100.0), finite(st.v_scale, 100.0)]);
        self.line("Tz");
        ps::push_num(&mut self.body, finite(st.tracking, 0.0));
        self.line(" Tt");
        self.line(if st.kerning.is_none() { "1 TA" } else { "0 TA" });
        let leading = st.leading.unwrap_or_else(|| p.justification.auto_leading_for(st.size));
        ps::push_nums(&mut self.body, &[finite(leading, size * 1.2), finite(p.space_before, 0.0)]);
        self.line("Tl");
        let roman = st.standard_vertical_roman;
        if self.roman != Some(roman) && (roman || self.roman.is_some() || needs_initial_roman) {
            self.roman = Some(roman);
            self.line(if roman { "0 TV" } else { "1 TV" });
        }
        if st.tate_chu_yoko != self.kumi {
            self.kumi = st.tate_chu_yoko;
            self.line(if self.kumi { "1 TY" } else { "0 TY" });
        }
        let language = language_id(st.language.as_deref()).unwrap_or(0);
        if language != self.language {
            self.language = language;
            let _ = writeln!(self.body, "%_ {language} XL");
        }
    }

    /// The paths of a run's glyphs `path` (in the type's space, where the layout's bounds are
    /// `bounds`) in style `style`, placed by the type's transform `xf` as the canvas paints them
    /// ([`vectorcraft_effects::paint_type_piece`]): one path, or when the transform stretches or
    /// shears a stroke, that stroke as a filled path over the run's fill. A stroke too complex
    /// or too thin for that keeps its weight scaled evenly, as a plain line ([`plain_line`]) when
    /// its outline at that weight fails or is empty too. A stroke whose dashes all miss the glyphs
    /// is left out, as on the canvas.
    pub(super) fn run_paths(&mut self, path: PathData, style: &CharStyle, bounds: Rect, xf: Affine) -> Vec<Node> {
        let mut piece = Node::path(vectorcraft_doc::NodeId(0), path, vectorcraft_doc::Appearance::default());
        let painted = vectorcraft_effects::try_live_outlines(|| {
            let mut fill = piece.clone();
            let stroke = vectorcraft_effects::paint_type_piece(&mut fill, style, bounds, xf);
            (fill, stroke)
        });
        match painted {
            Ok((fill, None))
                if !style.has_stroke()
                    || fill.appearance.stroke().is_some()
                    || piece.path_data().is_some_and(|p| draws_nothing(p, &style.stroke_layer())) =>
            {
                vec![fill]
            }
            Ok((fill, Some(stroke))) => {
                self.warn(STROKES);
                if style.fill.is_none() { vec![stroke] } else { vec![fill, stroke] }
            }
            Ok((_, None)) | Err(_) => {
                self.warn(TYPE_STROKES);
                let mut ap = style.appearance();
                ap.pin_gradients(bounds);
                piece.appearance = ap.into();
                piece.transform(xf, vectorcraft_doc::Scaling { strokes: true, patterns: true, ..Default::default() });
                // `shape` writes a stroke that isn't direct as its outline, which must be whole.
                let plain = piece.appearance.stroke().filter(|s| !direct_stroke(s)).and_then(|s| {
                    let outline = stroke::try_outline_region(piece.path_data()?, FillRule::NonZero, s);
                    (!outline.is_ok_and(|o| !o.is_empty())).then(|| plain_line(s))
                });
                if let Some(plain) = plain
                    && let Some(s) = piece.appearance.stroke_mut()
                {
                    let faded = matches!(&s.paint, Paint::Gradient(g) if g.gradient.stops.iter().any(|s| s.opacity < 1.0));
                    *s = plain;
                    if faded {
                        self.warn(TRANSPARENCY);
                    }
                }
                vec![piece]
            }
        }
    }

    /// The paths of a run's glyphs ([`Self::run_paths`]), written in a space of the type's own size,
    /// where its dashes have the lengths that decide whether they are drawn. In a tile that is drawn
    /// enlarged they are made at the size they are drawn at, so their outlined strokes are as smooth
    /// there. Dashes too short to draw at the size the style has them leave the line solid at any size.
    pub(super) fn run_art(&mut self, path: PathData, style: &CharStyle, bounds: Rect, xf: Affine) {
        let solid;
        let style = if style.stroke_dash.as_ref().is_some_and(|dash| !dash.is_drawn()) {
            solid = CharStyle { stroke_dash: None, ..style.clone() };
            &solid
        } else {
            style
        };
        let to_art = self.to_art;
        let stretch = vectorcraft_doc::image_quad::max_stretch(to_art);
        let enlarged = if stretch.is_finite() { stretch.max(1.0) } else { 1.0 };
        let scale = xf.determinant().abs().sqrt();
        let scale = if scale > 0.0 && scale.is_finite() { scale } else { 1.0 };
        let own = enlarged.recip() * scale.recip();
        for mut n in self.run_paths(path, style, bounds, Affine::scale(enlarged) * xf) {
            n.transform(Affine::scale(own), vectorcraft_doc::Scaling { strokes: true, patterns: true, ..Default::default() });
            if let Some(path) = n.path_data() {
                self.to_art = to_art * Affine::scale(scale);
                self.shape(&n, path, FillRule::NonZero);
                self.to_art = to_art;
            }
        }
    }

    /// Type as its glyphs' outlines with their underline and strikethrough bars: a group of the
    /// paths of each run ([`Self::run_art`]) over the run's color glyphs, then the art of the inline
    /// graphics over the characters ([`Self::inline_graphics`]). `n` is the object that holds `t`.
    fn outlines(&mut self, n: &Node, t: &TextObject) {
        let resolved = self.doc.inline_resolved(t);
        let t = &*resolved;
        let db = vectorcraft_text::FontDb::global();
        let layout = vectorcraft_text::laid_out(t);
        let carried = carried_styles(t);
        self.written_type.note_outlined(db, t, &layout, &|_| true, &|st| carries(&carried, st));
        let bars = vectorcraft_text::decorations(&layout, db, t);
        self.line("u");
        let glyphs = vectorcraft_text::ByRun::new(&layout.glyphs, t.runs.len(), |g| g.run);
        let ruby = vectorcraft_text::ByRun::new(&layout.ruby, t.runs.len(), |g| g.run);
        let bars = vectorcraft_text::ByRun::new(&bars, t.runs.len(), |(run, _)| *run);
        for (i, run) in t.runs.iter().enumerate() {
            let stroked = run.style.has_stroke();
            let mut outlined = vectorcraft_effects::TypePaths::default();
            for (_, g) in glyphs.of(i) {
                outlined.push(&g.outline, stroked);
                // Colour bitmap glyphs (emoji): their images, which the run's paint doesn't paint.
                if let Some((image, to_text)) = g.placed_image() {
                    self.image(Some(&image.blob), false, image.width, image.height, t.xf * to_text, None);
                }
                // COLR glyphs: their layers, as art, locked as the type is.
                if let Some(art) = g.placed_colour(t.xf) {
                    self.node(&art, self.locked);
                }
            }
            // Ruby (furigana) glyphs in their base text's run's paint, and the run's underline and
            // strikethrough bars, as the canvas draws them.
            for outline in ruby.of(i).map(|(_, g)| &g.outline).chain(bars.of(i).map(|(_, (_, bar))| bar)) {
                outlined.push(outline, stroked);
            }
            if outlined.is_empty() {
                continue;
            }
            // One path holds the run's fill and stroke, unless the fill covers another area on it.
            if run.style.fill.is_none() || outlined.fills_alike() {
                self.run_art(PathData::from_bezpath(outlined.stroke()), &run.style, layout.bounds, t.xf);
            } else {
                let fill = CharStyle { stroke: Paint::None, ..run.style.clone() };
                self.run_art(PathData::from_bezpath(outlined.fill()), &fill, layout.bounds, t.xf);
                let stroke = CharStyle { fill: Paint::None, ..run.style.clone() };
                self.run_art(PathData::from_bezpath(outlined.stroke()), &stroke, layout.bounds, t.xf);
            }
        }
        self.inline_graphics(n);
        self.line("U");
    }

    /// The art of the symbols that type `n` shows as inline graphics, where the type places it
    /// ([`vectorcraft_effects::inline_graphics_art`]). When a limit leaves some of it out, none of the
    /// graphics of `n` are written, with a warning. The fills and strokes of the groups in them, such as
    /// the steps of a blend, are written as paths ([`vectorcraft_effects::expand_painted`]).
    fn inline_graphics(&mut self, n: &Node) {
        if vectorcraft_effects::inline_symbols(n).next().is_none() {
            return;
        }
        let Some(graphics) = vectorcraft_effects::inline_graphics_art(self.doc, n) else {
            self.warn(TYPE_GRAPHICS);
            return;
        };
        let locked = self.locked;
        for graphic in graphics {
            self.warn(LIVE);
            let (mut art, painted) = vectorcraft_effects::expand_painted(self.doc, || graphic);
            if !painted {
                self.warn(vectorcraft_effects::GROUP_PAINT_LEFT_OUT);
            }
            if self.brush_overprints {
                vectorcraft_brush::mark_brush_overprints(&mut art);
            }
            self.node(&art, locked);
        }
        self.lock(locked);
    }

    // ---------- images ----------

    /// An image (§8): `%AI5_File:`, `%AI5_BeginRaster`, its matrix (an art-space matrix applied to
    /// the pixels with their rows running downwards, `(u, -v)`) as `[ a b c d tx ty ]` and its
    /// operands with `XI`, its RGB samples in hex on comment lines of [`HEX_LINE`] digits,
    /// `%AI5_EndRaster`, then `F`. §8.4's examples have no `F`; without it, an app reading the file
    /// can leave out an image in a clipping group and the art after it. No path is open there, so
    /// the `F` paints nothing. `blob` holds the pixels, placed as a grid of `width` × `height`
    /// by `xf`, and `colorize` is the solid color the image is colorized with, whether it
    /// overprints and whether it is opaque ([`vectorcraft_doc::NodeExtras::colorize_opaque`]). A
    /// colorized image that is not opaque and whose pixels are all black or white is written as an image
    /// mask (ImageMask 1, §8.1): its color as the fill with its fill overprint, then 1-bit
    /// samples, a 0 bit for each black pixel, which takes the color, and a 1 bit for each white
    /// pixel, which is clear. Another colorized image is written with
    /// its color in its pixels over white, in RGB (an opaque one as its color tinted to each
    /// pixel's darkness, then converted): a spot color or overprint it has is left out,
    /// with a warning. In a clipping group, an image whose pixels were written whole
    /// already is written as the part of them the group shows ([`ai_ops::image_window`]).
    fn image(&mut self, blob: Option<&ImageBlob>, embedded: bool, width: u32, height: u32, xf: Affine, colorize: Option<(&Paint, bool, bool)>) {
        let flip = Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, 0.0]);
        let m = self.to_art * xf * flip;
        if !invertible(m) {
            return;
        }
        if blob.is_some_and(|b| b.bytes.is_empty()) {
            self.warn(LARGE_IMAGE);
            return;
        }
        let Some((blob, img)) = blob.and_then(|b| Some((b, self.decoded(b, embedded)?))) else {
            self.warn(UNDECODED);
            return;
        };
        let (w, h) = (img.width(), img.height());
        if w == 0 || h == 0 || u64::from(w) * u64::from(h) > MAX_IMAGE_PIXELS {
            self.warn(LARGE_IMAGE);
            return;
        }
        // The object places the image's own pixel grid (its width × height) wherever the file's is.
        let fit = Affine::scale_non_uniform(f64::from(width.max(1)) / f64::from(w), f64::from(height.max(1)) / f64::from(h));
        let coverage = match colorize {
            Some((paint, overprint, opaque)) => {
                let Some(coverage) = self.coverage(blob, opaque).filter(|c| (c.0, c.1) == (w, h)) else {
                    self.warn(UNDECODED);
                    return;
                };
                Some((paint, overprint, opaque, coverage))
            }
            None => None,
        };
        // An image written whole already, cut to a clipping group: the part the group shows, placed
        // where it is in the image (the pieces of a warped image each show a small part of the same one).
        let key = Arc::as_ptr(&blob.bytes) as usize;
        let window = if self.whole_images.contains_key(&key) { ai_ops::image_window(&self.clips, self.to_art * xf * fit, (w, h)) } else { None };
        if window.is_none() {
            self.whole_images.insert(key, blob.bytes.clone());
        }
        let window = window.unwrap_or([0, 0, w, h]);
        let [x0, y0, x1, y1] = window;
        let m = self.to_art * xf * fit * Affine::translate((f64::from(x0), f64::from(y0))) * flip;
        let (w, h) = (x1 - x0, y1 - y0);
        if let Some((paint, overprint, opaque, coverage)) = coverage {
            let alpha = coverage.3.as_ref().map(|alpha| ai_ops::window_samples(alpha, img.width(), 1, window));
            let coverage = ai_ops::window_samples(&coverage.2, img.width(), 1, window);
            if !opaque && coverage.iter().all(|&v| v == 0 || v == 255) {
                let stride = (w as usize).div_ceil(8);
                let mut bits = vec![0xFF; stride.saturating_mul(h as usize)];
                for (i, _) in coverage.iter().enumerate().filter(|(_, v)| **v == 255) {
                    let (x, y) = (i % w as usize, i / w as usize);
                    if let Some(byte) = bits.get_mut(y * stride + x / 8) {
                        *byte &= !(0x80 >> (x % 8));
                    }
                }
                self.color(paint, false);
                self.line(if overprint { "1 O" } else { "0 O" });
                self.raster(m, &format!("0 0 {w} {h} {w} {h} 1 1 0 0 0 1"), &bits);
                return;
            }
            // Raster pixels are RGB: a spot ink and overprinting have no place in them.
            if overprint || matches!(self.ink(paint), Ink::Spot { .. }) {
                self.warn(IMAGE_INK);
            }
            let color = paint.color().unwrap_or(Color::gray(1.0));
            // The color each pair of a tint and an alpha shows, worked out once.
            let mut shown = vec![None; 1 << 16];
            let samples: Vec<u8> = coverage
                .iter()
                .enumerate()
                .flat_map(|(i, &a)| {
                    // `a` of an opaque image is how dark the stored pixel is: the source inks are
                    // scaled by it before they are converted.
                    let (tint, alpha) = if opaque { (a, alpha.as_ref().and_then(|alpha| alpha.get(i)).copied().unwrap_or(255)) } else { (255, a) };
                    *shown[usize::from(tint) * 256 + usize::from(alpha)]
                        .get_or_insert_with(|| over_paper(self.doc, &color.tinted(f32::from(tint) / 255.0), alpha))
                })
                .collect();
            // An opaque image loses only the alpha of its own pixels, if they have any.
            if !opaque || self.has_transparency(blob) {
                self.warn(IMAGE_ALPHA);
            }
            self.raster(m, &format!("0 0 {w} {h} {w} {h} 8 3 0 0 0 0"), &samples);
            return;
        }
        let rgba = img.crop_imm(x0, y0, w, h).to_rgba8();
        let mut samples = Vec::with_capacity(rgba.len() / 4 * 3);
        let mut see_through = false;
        for px in rgba.pixels() {
            let [r, g, b, a] = px.0;
            if a < 255 {
                see_through = true;
            }
            samples.extend([over(r, a), over(g, a), over(b, a)]);
        }
        if see_through {
            self.warn(IMAGE_ALPHA);
        }
        self.raster(m, &format!("0 0 {w} {h} {w} {h} 8 3 0 0 0 0"), &samples);
    }

    /// The pixels of `blob` in sRGB, converted from the profile it embeds, decoded once for images
    /// that follow one another with the same data. A CMYK image's are as the canvas shows them,
    /// through the CMYK profile it embeds with `embedded`.
    fn decoded(&mut self, blob: &ImageBlob, embedded: bool) -> Option<Arc<image::DynamicImage>> {
        if self.last_embedded == embedded
            && let Some((last, img)) = &self.last_image
            && Arc::ptr_eq(&last.bytes, &blob.bytes)
            && last.mime == blob.mime
        {
            return img.clone();
        }
        let too_large = |w: u32, h: u32| w == 0 || h == 0 || u64::from(w) * u64::from(h) > MAX_IMAGE_PIXELS;
        let img = if vectorcraft_doc::header_size(&blob.bytes).is_some_and(|(w, h)| too_large(w, h)) {
            None
        } else {
            match vectorcraft_render::cmyk_rgba(blob, embedded) {
                // Without enough memory for its inks, the image is left out.
                Err(_) => None,
                Ok(Some((w, h, rgba))) => image::RgbaImage::from_raw(w, h, rgba).map(image::DynamicImage::ImageRgba8),
                Ok(None) => vectorcraft_doc::decode::decode_within(&blob.bytes, MAX_IMAGE_PIXELS.saturating_mul(8))
                    .ok()
                    .flatten()
                    .map(|(img, icc)| vectorcraft_doc::source_icc::in_srgb(img, icc.as_deref()))
                    .filter(|img| !too_large(img.width(), img.height())),
            }
        }
        .map(Arc::new);
        self.last_image = Some((blob.clone(), img.clone()));
        self.last_embedded = embedded;
        self.last_coverage = None;
        self.last_alpha = None;
        img
    }

    /// Source alpha, scanned once for consecutive pieces of the last decoded image.
    fn has_transparency(&mut self, blob: &ImageBlob) -> bool {
        if let Some(alpha) = self.last_alpha {
            return alpha;
        }
        #[cfg(test)]
        ALPHA_RUNS.with(|n| n.set(n.get() + 1));
        let alpha = blob.has_transparency();
        self.last_alpha = Some(alpha);
        alpha
    }

    /// How much of its color each pixel of `blob` shows, colorized and `opaque` or not
    /// ([`colorized_coverage`]), from the numbers the image stores. Worked out once for images that
    /// follow one another with the same data, as [`Self::decoded`] decodes them.
    fn coverage(&mut self, blob: &ImageBlob, opaque: bool) -> Option<Coverage> {
        let last = self.last_image.as_ref().is_some_and(|(last, _)| Arc::ptr_eq(&last.bytes, &blob.bytes) && last.mime == blob.mime);
        if last
            && let Some((of, coverage)) = &self.last_coverage
            && *of == opaque
        {
            return coverage.clone();
        }
        #[cfg(test)]
        COVERAGE_RUNS.with(|n| n.set(n.get() + 1));
        let coverage = colorized_coverage(blob, opaque).map(Arc::new);
        if last {
            self.last_coverage = Some((opaque, coverage.clone()));
        }
        coverage
    }

    /// Appends `samples` to `s` as upper-case hex digits on comment lines: each line starts with `%`,
    /// holds [`HEX_LINE`] digits (the last line may hold fewer) and ends with a newline. An empty
    /// `samples` appends no line.
    pub(super) fn push_hex(s: &mut String, samples: &[u8]) {
        const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
        const PER_LINE: usize = HEX_LINE / 2;
        const _: () = assert!(HEX_LINE > 0 && HEX_LINE.is_multiple_of(2));
        let lines = samples.len().div_ceil(PER_LINE);
        s.reserve(samples.len().saturating_mul(2).saturating_add(lines.saturating_mul(2)));
        for line in samples.chunks(PER_LINE) {
            s.push('%');
            for &c in line {
                s.push(char::from(DIGITS[usize::from(c >> 4)]));
                s.push(char::from(DIGITS[usize::from(c & 0x0F)]));
            }
            s.push('\n');
        }
    }

    /// An image's lines (§8.4): `%AI5_File:`, `%AI5_BeginRaster`, matrix `m` as `[ a b c d tx ty ]`
    /// and the numbers `operands` with `XI`, `samples` in hex on comment lines of [`HEX_LINE`]
    /// digits, `%AI5_EndRaster`, then `F`.
    fn raster(&mut self, m: Affine, operands: &str, samples: &[u8]) {
        let [a, b, c, d, e, f] = m.as_coeffs();
        let s = &mut self.body;
        s.push_str("%AI5_File:\n%AI5_BeginRaster\n[ ");
        ps::push_nums(s, &[a, b, c, d, e, f]);
        let _ = writeln!(s, "] {operands} XI");
        Self::push_hex(s, samples);
        s.push_str("%AI5_EndRaster\nF\n");
    }
}

/// Names kept apart: a name already given is numbered, as the first free `name 2`, `name 3`…
#[derive(Default)]
pub(super) struct Numbered {
    taken: std::collections::HashSet<String>,
    /// The number to try first for each name already given, after the numbers it was given.
    next: std::collections::HashMap<String, usize>,
    /// The names given, in order, for [`SCANNED_NAMES`].
    #[cfg(test)]
    given: Vec<String>,
}

impl Numbered {
    /// `base`, or the first free `base 2`, `base 3`… when `base` is taken; it is then taken.
    pub(super) fn take(&mut self, base: String) -> String {
        #[cfg(test)]
        if SCANNED_NAMES.with(std::cell::Cell::get) {
            let mut name = base.clone();
            let mut i = 1;
            while self.given.contains(&name) {
                i += 1;
                name = format!("{base} {i}");
            }
            self.given.push(name.clone());
            return name;
        }
        let name = if self.taken.contains(&base) {
            // Names are never given back, so every number below `from` is still taken. Of the
            // numbers `from..=tries`, at least one is free.
            let from = self.next.get(&base).copied().unwrap_or(2);
            let tries = from.saturating_add(self.taken.len());
            let i = (from..tries).find(|i| !self.taken.contains(&format!("{base} {i}"))).unwrap_or(tries);
            self.next.insert(base.clone(), i.saturating_add(1));
            format!("{base} {i}")
        } else {
            base
        };
        self.taken.insert(name.clone());
        #[cfg(test)]
        self.given.push(name.clone());
        name
    }
}
