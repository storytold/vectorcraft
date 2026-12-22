//! Paste: a decoded craft-objects payload as a [`Clipboard`].

use std::collections::HashMap;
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
use vectorcraft_doc::{Appearance, AppearanceItem, Document, ImageBlob, ImageObject, Knockout, LinkInfo, Node, NodeId, NodeKind, TextObject};

use super::super::Clipboard;
use super::text;
use super::write::ARROWHEAD_WIDTHS;

pub(super) fn read(decoded: Decoded, destination: &Cms) -> (Clipboard, Report) {
    let Decoded { mut payload, mut report } = decoded;
    let lifted = payload.lift_inline_tables(&mut report);
    let mut r = Reader {
        doc: Document::new(100.0, 100.0),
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
    r.doc.layers = vec![Arc::new(layer)];
    r.doc.fix_next_id();
    let mut clip = Clipboard::from_document(&r.doc);
    clip.source_artboard = r.payload.page.map(|size| Rect::from_origin_size(Point::ZERO, size));
    clip.source_profiles = Some([destination.settings().rgb.clone(), destination.settings().cmyk.clone()]);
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
            if !self.doc.swatches.iter().any(|d| d.name == s.name) {
                self.doc.swatches.push(s);
            }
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
                let [r, g, b] = if self.destination.uses_rgb_icc(profile) { rgb } else { self.destination.tagged_to_rgb(profile, &rgb)? };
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
        if !self.doc.swatches.iter().any(|s| s.name == ink) {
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
            self.doc.swatches.push(Swatch { name: ink.to_string(), paint: Paint::solid(full), global: true, spot: true });
        }
        ink.to_string()
    }
}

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
        let bytes = [cms::SRGB, cms::DISPLAY_P3]
            .into_iter()
            .filter_map(|name| cms::icc_bytes(name).ok())
            .find(|bytes| super::write::icc_hash(bytes) == profile.icc_hash)?;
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

/// The path a `file:` URI names, read as the document links read a stored `file:` URL
/// ([`craft_docpath::resolve`]): the scheme in any letter case, an empty or `localhost` host,
/// escapes decoded and the query and fragment left out. A Windows drive or network path is kept on
/// every platform, and a path rooted without a drive is kept for the document link to anchor; the
/// document link checks the share when it is followed. `None` for another scheme, an escape that
/// is not UTF-8, a control character or a relative path.
pub(super) fn file_path(uri: &str) -> Option<String> {
    let rest = uri.get(..5).filter(|scheme| scheme.eq_ignore_ascii_case("file:")).and(uri.get(5..))?;
    decoded(rest.split(['?', '#']).next().unwrap_or_default())?;
    let path = match craft_docpath::resolve(uri, None) {
        Ok(path) => path,
        Err(refused @ (craft_docpath::Refused::Network | craft_docpath::Refused::Device)) => network_path(rest, refused)?,
        Err(_) => return None,
    };
    if !rooted(&path) {
        return None;
    }
    path.into_os_string().into_string().ok()
}

/// Whether `path` is absolute here, starts with a separator, or is a Windows drive path (`C:\`).
fn rooted(path: &std::path::Path) -> bool {
    path.is_absolute()
        || path
            .to_str()
            .is_some_and(|path| path.starts_with(['/', '\\']) || matches!(path.as_bytes(), [letter, b':', b'\\', ..] if letter.is_ascii_alphabetic()))
}

/// The path of `file:` followed by `rest` when the shared reader refused it, `refused`, as another
/// computer's file or a device path: `//server/share/f`, `////server/share/f`, or a Windows verbatim
/// path in a URI with an empty authority (`////%3F/UNC/server/share/f`, `////%3F/C:/f`). The server
/// is the segment before the first separator, decoded on its own; the rest is decoded and split at either
/// separator. A network path resolves as a link in a document on its share, and a verbatim path in
/// its plain form. `None` when a path refused as a device is not verbatim, when the server or share
/// is empty or only dots and spaces, or holds a character Windows allows in neither name (a
/// separator or one of `: * ? " < > |`), when the server is `localhost`, and for a verbatim path whose
/// plain form would name another file: a name that ends in a dot or a space, or an empty name before
/// the last, or a drive prefix with no following separator.
fn network_path(rest: &str, refused: craft_docpath::Refused) -> Option<std::path::PathBuf> {
    let tail = rest.strip_prefix("////").or_else(|| rest.strip_prefix("//"))?;
    let raw = tail.split(['?', '#']).next()?;
    let (raw_first, raw_remainder) = raw.split_once(['/', '\\']).unwrap_or((raw, ""));
    let first = decoded(raw_first)?;
    let remainder = decoded(raw_remainder)?;
    let mut segments = remainder.split(['/', '\\']);
    let server = if first == "?" && rest.starts_with("////") {
        let prefix = segments.next()?;
        if segments.clone().any(|segment| segment.ends_with(['.', ' '])) || segments.clone().rev().skip(1).any(str::is_empty) {
            return None;
        }
        if matches!(prefix.as_bytes(), [letter, b':'] if letter.is_ascii_alphabetic()) {
            segments.clone().next()?;
            let path = segments.collect::<Vec<_>>().join(r"\");
            return craft_docpath::resolve(&format!(r"{prefix}\{path}"), None).ok();
        }
        if !prefix.eq_ignore_ascii_case("UNC") {
            return None;
        }
        segments.next()?
    } else {
        if refused != craft_docpath::Refused::Network {
            return None;
        }
        &first
    };
    let share = segments.next()?;
    let plain = |part: &str| !part.trim_matches(['.', ' ']).is_empty() && !part.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']);
    if !plain(server) || !plain(share) || server.eq_ignore_ascii_case("localhost") {
        return None;
    }
    let document = format!(r"\\{server}\{share}\document");
    let path = segments.collect::<Vec<_>>().join(r"\");
    craft_docpath::resolve(&format!(r"\\{server}\{share}\{path}"), Some(std::path::Path::new(&document))).ok()
}

/// `path` with its percent escapes decoded once; `None` when the result is not UTF-8.
fn decoded(path: &str) -> Option<String> {
    let hex = |b: Option<&u8>| b.and_then(|b| char::from(*b).to_digit(16));
    let bytes = path.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        match (b, hex(bytes.get(i + 1)), hex(bytes.get(i + 2))) {
            (b'%', Some(h), Some(l)) => {
                decoded.extend(u8::try_from(h * 16 + l));
                i += 3;
            }
            _ => {
                decoded.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(decoded).ok()
}
