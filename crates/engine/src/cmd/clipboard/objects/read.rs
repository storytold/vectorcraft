//! Paste: a decoded craft-objects payload as a [`Clipboard`].

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{Affine, Point, Rect};
use craft_objects::model::{
    self as co, Align, ArrowheadShape, Cap, ClipMode, Colour, ColourSpace, Fallback, Feature, GradientShape, Join, LiftedTable, NodeKind as CoKind,
    SubPath,
};
use craft_objects::{Decoded, Payload, Report};
use vectorcraft_color::cms::{self, Cms, IccProfile, ProfileKind};
use vectorcraft_color::{BlendMode, Color, Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop, Paint, Swatch};
use vectorcraft_doc::appearance::{ArrowAlign, Arrowhead, Dash, FillLayer, LineCap, LineJoin, StrokeAlign, StrokeLayer};
use vectorcraft_doc::{
    Appearance, AppearanceItem, ColorProfiles, Document, ImageBlob, ImageObject, Knockout, LinkInfo, Node, NodeId, NodeKind, TextObject,
};

use super::super::Clipboard;
use super::text;
use super::write::ARROWHEAD_WIDTHS;

/// The most swatches the paints of a paste link to, those made for spot inks included: VectorCraft's
/// own limit. Paints of the others keep their colors without a link.
pub(super) const MAX_LINKED: usize = 10_000;

#[cfg(test)]
thread_local! {
    /// How many times [`Reader::has_swatch`] has looked a swatch up by name on this thread.
    pub(super) static SWATCH_LOOKUPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(super) fn read(decoded: Decoded, destination: &Cms) -> (Clipboard, Report) {
    let fonts = crate::cmd::fonts::generation();
    let Decoded { mut payload, mut report } = decoded;
    let lifted = payload.lift_inline_tables(&mut report);
    let mut r = Reader {
        doc: Document::new(100.0, 100.0),
        swatch_names: HashSet::new(),
        payload,
        report,
        next_id: 0,
        texts: HashMap::new(),
        frame_ids: HashMap::new(),
        threads: Vec::new(),
        destination,
        profiles: HashMap::new(),
    };
    r.doc.swatches = Default::default();
    r.doc.images = Default::default();
    r.swatches();
    // Tables go below the text they were lifted from, so that text is laid out first; then every
    // table explodes into objects whose cell text is prepared with it.
    if !lifted.is_empty() {
        let roots = std::mem::take(&mut r.payload.nodes);
        text::prepare(&mut r, &roots);
        r.payload.nodes = roots;
        r.place(lifted);
    }
    r.payload.explode_tables(&mut r.report);
    let roots = std::mem::take(&mut r.payload.nodes);
    text::prepare(&mut r, &roots);
    let nodes: Vec<Arc<Node>> = roots.into_iter().filter_map(|n| r.node(n)).map(Arc::new).collect();
    for thread in &r.threads {
        if let Some(frames) = thread.iter().map(|id| r.frame_ids.get(id).copied()).collect::<Option<Vec<_>>>() {
            r.doc.text_threads.push(frames);
        } else {
            r.report.drop_feature(Feature::ThreadedText);
        }
    }
    let mut layer = Node::layer(r.id(), "Pasted", vectorcraft_doc::LayerColor::Preset(0));
    if let Some(children) = layer.children_mut() {
        *children = nodes;
    }
    // The strokes have the scale of every transform they paste through.
    layer.keep_strokes_in_range();
    r.doc.layers = vec![Arc::new(layer)];
    r.limit_links();
    r.doc.fix_next_id();
    Clipboard::measure_read(&mut r.doc, fonts);
    let mut clip = Clipboard::from_document(&r.doc);
    clip.source_artboard = r.payload.page.map(|size| Rect::from_origin_size(Point::ZERO, size));
    let [rgb, cmyk] = [destination.settings().rgb.clone(), destination.settings().cmyk.clone()];
    // The colors were converted into the destination's spaces, so the SVG, PNG and PDF made of the
    // clipboard show them through those spaces too.
    let working = cms::working_settings();
    let own = |name: &str, working: &str| (cms::canonical_name(name) != cms::canonical_name(working)).then(|| name.to_string());
    let settings = &mut clip.source_settings;
    settings.color_profiles = ColorProfiles { rgb: own(&rgb, &working.rgb), cmyk: own(&cmyk, &working.cmyk) };
    let owners = crate::cmd::colormgmt::carried_owners([settings.color_profiles.rgb.as_deref(), settings.color_profiles.cmyk.as_deref()]);
    settings.profile_owners.extend(owners);
    clip.source_profiles = Some([rgb, cmyk]);
    (clip, r.report)
}

/// Put `node` just after node `frame`, among `nodes` or a group's members, placed by `xf` in
/// `frame`'s own space. `node` is `None` once placed.
fn insert_after(nodes: &mut Vec<co::Node>, frame: co::NodeId, xf: Affine, node: &mut Option<co::Node>) {
    for i in 0..nodes.len() {
        if nodes[i].id == frame {
            if let Some(mut n) = node.take() {
                n.transform = Some(nodes[i].transform.unwrap_or(Affine::IDENTITY) * xf);
                nodes.insert(i + 1, n);
            }
            return;
        }
        if let CoKind::Group(g) = &mut nodes[i].kind {
            insert_after(&mut g.children, frame, xf, node);
            if node.is_none() {
                return;
            }
        }
    }
}

pub(super) struct Reader<'a> {
    /// Receives the swatches, images and text styles the nodes use.
    pub(super) doc: Document,
    /// The names of `doc`'s swatches, which [`Self::add_swatch`] adds.
    swatch_names: HashSet<String>,
    /// The payload's tables (its nodes are taken out).
    pub(super) payload: Payload,
    pub(super) report: Report,
    next_id: u64,
    /// The type each text node pastes as, in its own space ([`text::prepare`]).
    pub(super) texts: HashMap<co::NodeId, TextObject>,
    pub(super) frame_ids: HashMap<co::NodeId, NodeId>,
    pub(super) threads: Vec<Vec<co::NodeId>>,
    destination: &'a Cms,
    profiles: HashMap<co::ProfileId, Option<Arc<IccProfile>>>,
}

impl Reader<'_> {
    pub(super) fn id(&mut self) -> NodeId {
        self.next_id += 1;
        NodeId(self.next_id)
    }

    /// Each table lifted out of a story placed by its story's frames and added after the frame
    /// that holds it. A table whose story has no frame left is dropped with it.
    fn place(&mut self, lifted: Vec<LiftedTable>) {
        for LiftedTable { story, after, node, .. } in lifted {
            let Some(frames) = self.payload.stories.get(story.0 as usize).map(|s| s.frames.clone()) else { continue };
            let CoKind::Table(table) = &node.kind else { continue };
            let Some((frame, xf)) = text::inline_table_place(self, &frames, after, table) else { continue };
            insert_after(&mut self.payload.nodes, frame, xf, &mut Some(node));
        }
    }

    /// The payload's swatches as document swatches, their paints unlinked.
    fn swatches(&mut self) {
        let list: Vec<Swatch> = self
            .payload
            .swatches
            .clone()
            .iter()
            .map(|s| Swatch { name: s.name.clone(), paint: self.paint(&s.paint, &mut 1.0, false), global: s.global, spot: s.spot })
            .collect();
        for s in list {
            if !self.has_swatch(&s.name) {
                self.add_swatch(s);
            }
        }
    }

    /// Whether the document has a swatch named `name`.
    fn has_swatch(&self, name: &str) -> bool {
        #[cfg(test)]
        SWATCH_LOOKUPS.with(|n| n.set(n.get() + 1));
        self.swatch_names.contains(name)
    }

    /// Adds `s`, whose name no swatch of the document has.
    fn add_swatch(&mut self, s: Swatch) {
        self.swatch_names.insert(s.name.clone());
        self.doc.swatches.push(s);
    }

    /// Limits the swatches that the pasted paints link to ([`MAX_LINKED`]) and reports the links
    /// removed, a spot ink's as a spot color.
    fn limit_links(&mut self) {
        let (_, cut) = self.doc.limit_linked_swatches(MAX_LINKED);
        for s in self.doc.swatches.iter().filter(|s| cut.contains(&s.name)) {
            self.report.drop_feature(if s.spot { Feature::SpotColour } else { Feature::Swatch });
        }
    }

    /// `n` in document coordinates: its transform baked into its geometry (an image's into its
    /// placement). `None` for a node VectorCraft can't draw, without a fallback it can.
    pub(super) fn node(&mut self, n: co::Node) -> Option<Node> {
        let mut out = match &n.kind {
            CoKind::Text(t) => text::from_objects(self, &n, t),
            _ => None,
        };
        let co::Node { name, visible, locked, opacity, blend, transform, fallback, kind, .. } = n;
        out = out.or_else(|| match kind {
            CoKind::Group(g) => self.group(g),
            CoKind::Path(p) => {
                let mut node = Node::path(self.id(), SubPath::to_geom(&p.subpaths), self.appearance(&p.fills, &p.strokes));
                if let NodeKind::Path { rule, .. } = &mut node.kind {
                    *rule = p.fill_rule.into();
                }
                Some(node)
            }
            CoKind::Image(img) => self.image(&img),
            _ => None,
        });
        if out.is_none() {
            out = fallback.and_then(|f| self.fallback(f));
        }
        let mut out = out?;
        out.name = Some(name).filter(|s| !s.is_empty());
        out.visible = visible;
        out.locked = locked;
        out.opacity = opacity.clamp(0.0, 1.0) as f32;
        out.blend = blend_mode(blend);
        if let Some(t) = transform {
            out.transform(t, true);
        }
        Some(out)
    }

    /// A node's fallback as a group of its nodes or an image of the rendered PNG.
    pub(super) fn fallback(&mut self, f: Fallback) -> Option<Node> {
        match f {
            Fallback::Nodes(nodes) => {
                let children = nodes.into_iter().filter_map(|n| self.node(n)).map(Arc::new).collect();
                Some(Node::group(self.id(), children))
            }
            Fallback::Image { asset, transform } => {
                let blob = ImageBlob::png(self.payload.assets.get(asset)?.bytes.clone());
                let (w, h) = blob.pixel_size()?;
                let mut node = self.image_node(blob, w, h, None)?;
                node.transform(transform, true);
                Some(node)
            }
            _ => None,
        }
    }

    fn group(&mut self, g: co::Group) -> Option<Node> {
        let clip = g.clip == ClipMode::Outline;
        let mut children: Vec<Node> = Vec::new();
        for (i, c) in g.children.into_iter().enumerate() {
            let first = i == 0;
            match self.node(c) {
                Some(n) => children.push(n),
                // A clip group whose clipping path can't be drawn would show what it hides.
                None if first && clip => return None,
                None => {}
            }
        }
        // test-lint: allow clip-by-place the format keeps the clipping path first, and this sets its mark
        if clip && let Some(first) = children.first_mut() {
            let mut clip_path = match &first.kind {
                // An image clips by its rectangle (and its own clip, a clip group of its own).
                NodeKind::Image(img) => {
                    let rect = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, f64::from(img.width), f64::from(img.height)));
                    let mut p = Node::path(first.id, rect, Appearance::default());
                    p.transform(img.xf, false);
                    p
                }
                _ => first.clone(),
            };
            clip_path.appearance = Default::default();
            clip_path.set_clipping_path(true);
            *first = clip_path;
            // The format keeps the clipping path first; a document keeps it on top of the art.
            children.rotate_left(1);
        }
        let mut node = Node::group(self.id(), children.into_iter().map(Arc::new).collect());
        if let NodeKind::Group { clip: c, .. } = &mut node.kind {
            *c = clip;
        }
        node.isolate = g.isolate;
        node.knockout = if g.knockout { Knockout::On } else { Knockout::Neutral };
        Some(node)
    }

    fn image(&mut self, img: &co::Image) -> Option<Node> {
        let asset = self.payload.assets.get(img.asset)?;
        let blob = ImageBlob::new(asset.mime.as_str(), asset.bytes.clone());
        let link = img.link.as_ref().and_then(|l| match file_path(&l.uri) {
            Some(path) => Some(LinkInfo { path, ..LinkInfo::default() }),
            None => {
                self.report.drop_feature(Feature::ImageLink);
                None
            }
        });
        let node = self.image_node(blob, img.width, img.height, link)?;
        let Some(clip) = &img.clip else { return Some(node) };
        let mut path = Node::path(self.id(), SubPath::to_geom(&clip.subpaths), Appearance::default());
        if let NodeKind::Path { rule, .. } = &mut path.kind {
            *rule = clip.fill_rule.into();
        }
        path.set_clipping_path(true);
        let mut group = Node::group(self.id(), vec![Arc::new(path), Arc::new(node)]);
        if let NodeKind::Group { clip, .. } = &mut group.kind {
            *clip = true;
        }
        Some(group)
    }

    fn image_node(&mut self, blob: ImageBlob, width: u32, height: u32, link: Option<LinkInfo>) -> Option<Node> {
        let key = blob.content_key();
        self.doc.images.entry(key.clone()).or_insert(blob);
        let img = ImageObject { key, width, height, xf: Affine::IDENTITY, link, placement: Default::default(), pixels: None };
        Some(Node::new(self.id(), NodeKind::Image(Box::new(img))))
    }

    /// Fills, then strokes, each a layer of its own.
    pub(super) fn appearance(&mut self, fills: &[co::Paint], strokes: &[co::Stroke]) -> Appearance {
        let mut items = Vec::new();
        for f in fills {
            let mut opacity = 1.0;
            let paint = self.paint(f, &mut opacity, true);
            items.push(AppearanceItem::Fill(FillLayer { opacity, ..FillLayer::new(paint) }));
        }
        for s in strokes {
            let mut opacity = 1.0;
            let paint = self.paint(&s.paint, &mut opacity, true);
            let mut st = StrokeLayer::new(paint, s.width);
            st.opacity = opacity;
            st.cap = match s.cap {
                Cap::Round => LineCap::Round,
                Cap::Square => LineCap::Square,
                _ => LineCap::Butt,
            };
            st.join = match s.join {
                Join::Round => LineJoin::Round,
                Join::Bevel => LineJoin::Bevel,
                _ => LineJoin::Miter,
            };
            st.miter_limit = s.miter;
            st.align = match s.align {
                Align::Inside => StrokeAlign::Inside,
                Align::Outside => StrokeAlign::Outside,
                _ => StrokeAlign::Center,
            };
            if !s.dash.is_empty() {
                st.dash = Some(Dash { pattern: s.dash.clone(), offset: s.dash_offset, align_corners: false });
            }
            let head = |a: Option<co::Arrowhead>| a.and_then(|a| arrowhead(a.shape).map(|h| (h, a.scale / ARROWHEAD_WIDTHS * 100.0)));
            let (start, end) = (head(s.arrowheads.start), head(s.arrowheads.end));
            st.start_arrow = start.as_ref().map(|(h, _)| h.clone());
            st.end_arrow = end.as_ref().map(|(h, _)| h.clone());
            st.arrow_scale = (start.map_or(100.0, |(_, s)| s), end.map_or(100.0, |(_, s)| s));
            st.arrow_align = ArrowAlign::Extend;
            items.push(AppearanceItem::Stroke(st));
        }
        Appearance { items, ..Appearance::default() }
    }

    /// `p` as a paint, its opacity into `opacity` (a solid's; a gradient's stops keep theirs).
    /// `link`: keep links to the global and spot swatches.
    pub(super) fn paint(&mut self, p: &co::Paint, opacity: &mut f32, link: bool) -> Paint {
        match p {
            co::Paint::Solid(s) => {
                *opacity = s.opacity.clamp(0.0, 1.0) as f32;
                let color = self.colour(&s.colour);
                let tint = s.tint.unwrap_or(1.0).clamp(0.0, 1.0) as f32;
                let mut swatch =
                    s.swatch.and_then(|id| self.payload.swatches.get(id.0 as usize)).filter(|w| w.global || w.spot).map(|w| w.name.clone());
                if !link {
                    swatch = None;
                } else if swatch.is_none()
                    && let Some(ink) = &s.colour.spot
                {
                    swatch = Some(self.spot_swatch(ink, &s.colour, tint));
                }
                Paint::Solid { tint: if swatch.is_some() { tint } else { 1.0 }, color, swatch }
            }
            co::Paint::Gradient(g) => self.gradient(g, link).map_or(Paint::None, |g| Paint::Gradient(Box::new(g))),
            _ => Paint::None,
        }
    }

    fn gradient(&mut self, g: &co::Gradient, link: bool) -> Option<GradientPaint> {
        let kind = match g.shape {
            GradientShape::Linear => GradientKind::Linear,
            GradientShape::Radial => GradientKind::Radial,
            _ => return None,
        };
        let mut stops = Vec::with_capacity(g.stops.len());
        for s in &g.stops {
            // VectorCraft's midpoints run from 13 % to 87 % of the way to the next stop.
            let midpoint = s.midpoint.clamp(0.13, 0.87);
            if midpoint != s.midpoint {
                self.report.drop_feature(Feature::GradientMidpoint);
            }
            stops.push(GradientStop {
                opacity: s.opacity.clamp(0.0, 1.0) as f32,
                midpoint: midpoint as f32,
                ..GradientStop::new(s.offset.clamp(0.0, 1.0) as f32, self.colour(&s.colour))
            });
        }
        let mut geom = GradientGeom { start: g.start, end: g.end, aspect: 1.0, focal: g.focal.filter(|f| *f != g.start) };
        if let Some(t) = g.transform {
            geom.transform(t, kind);
        }
        let mut paint = GradientPaint::new(Gradient::new(kind, stops));
        paint.geom = Some(geom);
        paint.angle = geom.angle_deg();
        let named = g.swatch.and_then(|id| self.payload.swatches.get(id.0 as usize)).map(|w| w.name.clone());
        paint.swatch = named.filter(|_| link);
        Some(paint)
    }

    fn colour(&mut self, c: &Colour) -> Color {
        if let Some(converted) = self.tagged_colour(c) {
            return converted;
        }
        if c.profile.is_some() {
            self.report.drop_feature(Feature::Profile);
        }
        let v = |i: usize| c.components.get(i).copied().unwrap_or(0.0) as f32;
        match c.space {
            ColourSpace::Cmyk => Color::cmyk(v(0), v(1), v(2), v(3)),
            // The format's gray is lightness (0 black); VectorCraft's is ink (0 white).
            ColourSpace::Gray => Color::gray(1.0 - v(0)),
            ColourSpace::Lab => Color::lab(v(0), v(1), v(2)),
            ColourSpace::Rgb if c.profile.is_none() && !self.destination.rgb_is_srgb() => {
                let srgb = [v(0), v(1), v(2)];
                let [r, g, b] = self.destination.assumed_srgb_to_rgb(srgb).unwrap_or_else(|| {
                    self.report.drop_feature(Feature::Profile);
                    srgb
                });
                Color::rgb(r, g, b)
            }
            _ => Color::rgb(v(0), v(1), v(2)),
        }
    }

    fn tagged_colour(&mut self, c: &Colour) -> Option<Color> {
        let id = c.profile?;
        let profile = self.profiles.entry(id).or_insert_with(|| read_profile(&self.payload, id)).as_ref()?;
        let component = |i: usize| c.components.get(i).copied().unwrap_or(0.0) as f32;
        match (c.space, profile.kind) {
            (ColourSpace::Rgb, ProfileKind::Rgb) => {
                let rgb = [component(0), component(1), component(2)];
                let [r, g, b] = self.destination.tagged_to_rgb(profile, &rgb)?;
                Some(Color::rgb(r, g, b))
            }
            (ColourSpace::Cmyk, ProfileKind::Cmyk) => {
                let inks = [component(0), component(1), component(2), component(3)];
                self.destination.tagged_cmyk(profile, inks)
            }
            (ColourSpace::Gray, ProfileKind::Gray) => {
                let [r, g, b] = self.destination.tagged_to_rgb(profile, &[component(0)])?;
                Some(Color::rgb(r, g, b))
            }
            _ => None,
        }
    }

    /// The spot swatch of ink `ink`, made from `color` at `tint` when the document has none.
    fn spot_swatch(&mut self, ink: &str, color: &Colour, tint: f32) -> String {
        if !self.has_swatch(ink) {
            // Recover the full ink in its own space before applying the profile transform.
            let full = if tint > 0.0 && tint < 1.0 {
                let mut full = color.clone();
                let paper = match full.space {
                    ColourSpace::Cmyk => [0.0; 4],
                    ColourSpace::Lab => [100.0, 0.0, 0.0, 0.0],
                    _ => [1.0; 4],
                };
                for (index, (channel, paper)) in full.components.iter_mut().zip(paper).enumerate() {
                    *channel = paper + (*channel - paper) / f64::from(tint);
                    *channel = match (full.space, index) {
                        (ColourSpace::Lab, 0) => channel.clamp(0.0, 100.0),
                        (ColourSpace::Lab, _) => *channel,
                        _ => channel.clamp(0.0, 1.0),
                    };
                }
                self.colour(&full)
            } else {
                self.colour(color)
            };
            self.add_swatch(Swatch { name: ink.to_string(), paint: Paint::solid(full), global: true, spot: true });
        }
        ink.to_string()
    }
}

/// The ID of the Display P3 profile that versions up to 0.27 wrote, which they put on the clipboard
/// without its bytes.
const EARLIER_DISPLAY_P3: &str = "debc00887d205cb9b3e6824a60bb4dd1";

fn read_profile(payload: &Payload, id: co::ProfileId) -> Option<Arc<IccProfile>> {
    let profile = payload.profiles.get(id.0 as usize)?;
    let parsed = if let Some(asset) = profile.bytes {
        let bytes = &payload.assets.get(asset)?.bytes;
        let space: [u8; 4] = bytes.get(16..20)?.try_into().ok()?;
        if !matches!(&space, b"RGB " | b"CMYK" | b"GRAY") || !vectorcraft_doc::cmyk::valid_icc(bytes, space) {
            return None;
        }
        IccProfile::from_bytes(None, bytes).ok()?
    } else {
        let known = |name: &&'static str| {
            let earlier = *name == cms::DISPLAY_P3 && profile.icc_hash == EARLIER_DISPLAY_P3;
            earlier || cms::icc_bytes(name).is_ok_and(|bytes| super::write::icc_hash(&bytes) == profile.icc_hash)
        };
        let bytes = cms::icc_bytes([cms::SRGB, cms::DISPLAY_P3].into_iter().find(known)?).ok()?;
        IccProfile::from_bytes(None, &bytes).ok()?
    };
    parsed.device_or_color_space().then(|| Arc::new(parsed))
}

fn arrowhead(s: ArrowheadShape) -> Option<Arrowhead> {
    Some(match s {
        ArrowheadShape::OpenArrow => Arrowhead::LineArrow,
        ArrowheadShape::Triangle => Arrowhead::Triangle,
        ArrowheadShape::Barbed => Arrowhead::Barbed,
        ArrowheadShape::Circle => Arrowhead::Circle,
        ArrowheadShape::CircleOpen => Arrowhead::CircleOpen,
        ArrowheadShape::Square => Arrowhead::Square,
        ArrowheadShape::SquareOpen => Arrowhead::SquareOpen,
        ArrowheadShape::Bar => Arrowhead::Bar,
        _ => return None,
    })
}

fn blend_mode(b: co::BlendMode) -> BlendMode {
    use co::BlendMode as B;
    match b {
        B::Multiply => BlendMode::Multiply,
        B::Screen => BlendMode::Screen,
        B::Overlay => BlendMode::Overlay,
        B::Darken => BlendMode::Darken,
        B::Lighten => BlendMode::Lighten,
        B::ColorDodge => BlendMode::ColorDodge,
        B::ColorBurn => BlendMode::ColorBurn,
        B::HardLight => BlendMode::HardLight,
        B::SoftLight => BlendMode::SoftLight,
        B::Difference => BlendMode::Difference,
        B::Exclusion => BlendMode::Exclusion,
        B::Hue => BlendMode::Hue,
        B::Saturation => BlendMode::Saturation,
        B::Color => BlendMode::Color,
        B::Luminosity => BlendMode::Luminosity,
        _ => BlendMode::Normal,
    }
}

/// Decode a file URL into a link path without accessing the file. Keep the clipboard's
/// existing path policy, including mapping a verbatim path only when its plain form
/// refers to the same file. Following the link still checks the destination document's share.
pub(super) fn file_path(uri: &str) -> Option<String> {
    if uri.chars().any(char::is_control) {
        return None;
    }
    let path = craft_docpath::read_file_url(uri).ok().or_else(|| read_escaped_windows_tail(uri))?;
    // Require an absolute spelling before passing the decoded text to resolve(), which
    // also accepts stored URLs. An encoded second file: scheme must never re-enter it.
    if !rooted(&path) {
        return None;
    }
    let resolved = if let Some(unc) = path.strip_prefix(r"\\") {
        // An authority of localhost is local, including when percent-escaped. Preserve
        // the existing refusal of a nested network path under that local authority.
        let url_path = uri.get(5..)?.split(['?', '#']).next()?;
        if !(url_path.strip_prefix("////").is_some_and(|tail| !tail.starts_with(['/', '\\']))
            || url_path.strip_prefix("//").is_some_and(|tail| {
                let authority = tail.split(['/', '\\']).next().unwrap_or_default();
                !authority.is_empty() && craft_docpath::read_file_url(&format!("file://{authority}/share")).is_ok_and(|host| host.starts_with(r"\\"))
            }))
        {
            return None;
        }
        resolve_network_or_verbatim(unc)?
    } else {
        craft_docpath::resolve(&path, None).ok()?
    };
    let path = resolved.into_os_string().into_string().ok()?;
    rooted(&path).then_some(path)
}

/// Some producers escape path separators after a literal boundary. Keep the original
/// server component intact, and also accept an escaped separator after a verbatim drive.
fn read_escaped_windows_tail(uri: &str) -> Option<String> {
    let (scheme, rest) = uri.split_once(':')?;
    if !scheme.eq_ignore_ascii_case("file") {
        return None;
    }
    let rest = rest.split(['?', '#']).next()?;
    let host_and_path = rest.strip_prefix("////").or_else(|| rest.strip_prefix("//"))?;
    let boundary = host_and_path.find(['/', '\\'])?;
    let (host, tail) = host_and_path.split_at(boundary);
    let expanded = tail.replace("%5C", "/").replace("%5c", "/").replace("%2F", "/").replace("%2f", "/");
    if expanded == tail {
        return None;
    }
    if rest.starts_with("////") && host.eq_ignore_ascii_case("%3F") {
        let path = craft_docpath::read_file_url(&format!("file:////{host}{expanded}")).ok()?;
        let drive = path.strip_prefix(r"\\?\")?;
        return matches!(drive.as_bytes(), [letter, b':', b'\\', ..] if letter.is_ascii_alphabetic()).then_some(path);
    }
    if host.is_empty() || !craft_docpath::read_file_url(&format!("file://{host}/share")).is_ok_and(|path| path.starts_with(r"\\")) {
        return None;
    }
    craft_docpath::read_file_url(&format!("file://{host}{expanded}")).ok()
}

fn rooted(path: &str) -> bool {
    path.starts_with(['/', '\\']) || matches!(path.as_bytes(), [letter, b':', b'/' | b'\\', ..] if letter.is_ascii_alphabetic())
}

fn resolve_network_or_verbatim(path: &str) -> Option<std::path::PathBuf> {
    let mut segments = path.split('\\');
    let first = segments.next()?;
    let server = if first == "?" {
        let prefix = segments.next()?;
        // Removing the prefix must not change what any component names.
        if segments.clone().any(|part| part.ends_with(['.', ' '])) || segments.clone().rev().skip(1).any(str::is_empty) {
            return None;
        }
        if matches!(prefix.as_bytes(), [letter, b':'] if letter.is_ascii_alphabetic()) {
            segments.clone().next()?;
            return craft_docpath::resolve(&format!(r"{prefix}\{}", segments.collect::<Vec<_>>().join(r"\")), None).ok();
        }
        if !prefix.eq_ignore_ascii_case("UNC") {
            return None;
        }
        segments.next()?
    } else {
        first
    };
    let share = segments.next()?;
    let plain = |part: &str| !part.trim_matches(['.', ' ']).is_empty() && !part.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']);
    if !plain(server) || !plain(share) || server.eq_ignore_ascii_case("localhost") {
        return None;
    }
    let root = format!(r"\\{server}\{share}");
    let document = format!(r"{root}\document");
    let path = segments.collect::<Vec<_>>().join(r"\");
    craft_docpath::resolve(&format!(r"{root}\{path}"), Some(std::path::Path::new(&document))).ok()
}
