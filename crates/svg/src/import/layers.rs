use super::convert::{aff, made_up};
use super::importer::{CSS_PX_PER_IN, PT_PER_IN};
use super::{Affine, Arc, FromStr, HashSet, Importer, LayerColor, Node, NodeId, NodeKind, Rect, Unit, XNode, roxmltree};
use crate::ImportSizing;
use craft_svg::tree::usvg;
use std::collections::HashMap;
use vectorcraft_doc::{BeyondCanvas, CanvasKind, MAX_COORD, MAX_COORD_INFINITE};

/// What marks a `<g>` as a layer or sublayer rather than a group: our export writes it on the layers
/// it writes inside layers, and on top-level layers without an id or with compositing effects.
/// (Inkscape's `inkscape:groupmode="layer"` counts too.)
pub(crate) const SUBLAYER: &str = "data-vc-layer";

/// The number of a layer that holds saved ruler guides and has no name in the file. The guides' own
/// `layer-mark` gives the same number.
pub(crate) const GUIDE_LAYER: &str = "data-vc-guide-layer";

/// The Inkscape namespace (its layers and their labels).
pub(super) const INKSCAPE: &str = "http://www.inkscape.org/namespaces/inkscape";

/// The layer name on root element `root` (`<svg id="Main">`, or its `data-name`), as exports of
/// one-layer documents write it. An Inkscape root's id (`svg8`) is one Inkscape made up, not a name.
pub(super) fn root_layer_name(root: XNode) -> Option<String> {
    root.attribute("data-name").or_else(|| root_layer_id(root)).map(str::trim).filter(|n| !n.is_empty()).map(str::to_string)
}

pub(super) fn root_layer_id<'a>(root: XNode<'a, '_>) -> Option<&'a str> {
    root.attribute("id").filter(|_| root.attribute((INKSCAPE, "version")).is_none())
}

/// The title the file gives root element `root`: the text of its first `<title>` child (the one
/// SVG 1.1 §5.4 and SVG 2 §5.4 give a document or element; a `<title>` inside a shape or group is
/// that element's tooltip, not the document's), its runs of white space made single spaces. `None`
/// without one, or when it is blank.
pub(super) fn root_title(root: XNode) -> Option<String> {
    let title = root.children().find(|c| c.is_element() && c.tag_name().name() == "title" && c.tag_name().namespace() == Some(super::SVG_NS))?;
    let text: Vec<&str> = title.descendants().filter_map(|n| n.text().filter(|_| n.is_text())).flat_map(str::split_whitespace).collect();
    (!text.is_empty()).then(|| text.join(" "))
}

/// Is element `g` a `<g>` marked as a layer ([`SUBLAYER`])? One with Inkscape's mark counts only with
/// an id: the id (or the label beside it) is its name.
pub(super) fn marked_layer(g: XNode) -> bool {
    g.tag_name().name() == "g"
        && (g.has_attribute(SUBLAYER) || g.attribute((INKSCAPE, "groupmode")) == Some("layer") && g.attribute("id").is_some_and(|id| !id.is_empty()))
}

/// Turn the groups made of elements marked as layers (`marked`, see [`marked_layer`]) right inside
/// layer `l` into its sublayers, in its colour, and theirs in turn. A marked group anywhere else
/// (in a group, a mask, a symbol) stays a group: only layers hold layers.
pub(super) fn promote_sublayers(l: &mut Node, marked: &HashSet<NodeId>) {
    let NodeKind::Layer { color, children, .. } = &mut l.kind else { return };
    let color = *color;
    for c in children.iter_mut().filter(|c| marked.contains(&c.id)) {
        let c = Arc::make_mut(c);
        if promote(c, color) {
            promote_sublayers(c, marked);
        }
    }
}

/// Turn group `n` into a layer in `color`, with what it has beside its members kept. Any other
/// object stays as it is (`false`).
fn promote(n: &mut Node, color: LayerColor) -> bool {
    let NodeKind::Group { children, clip } = &mut n.kind else { return false };
    let mut layer = Node::layer(n.id, "", color);
    layer.set_clips(*clip);
    if let Some(ch) = layer.children_mut() {
        *ch = std::mem::take(children);
    }
    n.kind = layer.kind;
    true
}

/// Remove top-level destinations from `names` in layer order, visiting each layer's sublayers
/// before the next top-level layer.
pub(super) fn retain_top_guide_layers(
    im: &mut Importer,
    art: &[usvg::Node],
    names: &mut HashSet<&str>,
    max_depth: usize,
    is_layer: impl Fn(&Importer, &usvg::Node) -> bool,
) {
    let mut layer_names = layer_names(im, art, &is_layer).into_iter();
    for c in art {
        let usvg::Node::Group(g) = c else { continue };
        if !is_layer(im, c) {
            continue;
        }
        let Some(layer) = im.reads_as_layer(g) else { continue };
        if let Some(name) = layer_names.next() {
            names.remove(name.as_str());
        }
        im.retain_guide_layers(layer, names, 1, max_depth);
    }
}

/// The names of the top-level layers in `art`, in order. One that the file gives no id is "Layer" and
/// its number, or the next number that no top-level layer has for its name.
pub(super) fn layer_names(im: &Importer, art: &[usvg::Node], is_layer: impl Fn(&Importer, &usvg::Node) -> bool) -> Vec<String> {
    let mut ids: Vec<&str> = vec![];
    for c in art {
        if let usvg::Node::Group(g) = c
            && is_layer(im, c)
            && let Some(layer) = im.reads_as_layer(g)
        {
            ids.push(layer.id());
        }
    }
    let unnamed = |id: &str| id.is_empty() || made_up(id);
    let taken: HashSet<&str> = ids.iter().filter(|id| !unnamed(id)).map(|id| im.name_of(id)).collect();
    let mut number = 0;
    let mut names = Vec::with_capacity(ids.len());
    for (index, id) in ids.iter().enumerate() {
        if !unnamed(id) {
            names.push(im.name_of(id).to_string());
            continue;
        }
        number = index.max(number) + 1;
        while taken.contains(format!("Layer {number}").as_str()) {
            number += 1;
        }
        names.push(format!("Layer {number}"));
    }
    names
}

/// The next top-level layer of the document, called `name` and made of `c`, which is group `g`. One
/// that does more than hold or clip its art is converted with its appearance before promotion, also
/// when it is empty. One whose filter's region cuts what it paints is a layer clipped to that region,
/// with the filtered layer in it. `None` past the limits of the import.
pub(super) fn top_layer(im: &mut Importer, c: &usvg::Node, g: &usvg::Group, base: Affine, name: String) -> Option<Node> {
    let layer = im.reads_as_layer(g)?;
    let color = LayerColor::Preset((im.doc.layers.len() % vectorcraft_doc::LAYER_COLORS.len()) as u8);
    if !std::ptr::eq(layer, g) || !im.only_clips(g) {
        // Conversion drops an empty group that is not reserved.
        im.guide_layers.insert(layer.id().to_string());
        if let Some(mut l) = im.node(c, base)
            && promote(&mut l, color)
        {
            l.name = Some(name);
            im.note_guide_layer(layer.id(), l.id);
            return Some(l);
        }
    }
    let ts = base * aff(g.transform());
    let mut art = im.children(g, ts);
    // A clip path with no shape shows nothing of the layer: it stays, empty.
    let clip = match im.clip(g) {
        Some(cp) => {
            art = im.clipped(cp, ts, art, &format!("layer '{name}'")).unwrap_or_default();
            !art.is_empty()
        }
        None => false,
    };
    let mut l = Node::layer(im.alloc_id()?, &name, color);
    l.set_clips(clip);
    l.knockout = im.knockout_of(g);
    l.isolate = im.is_set_to_isolate(g) || im.limits_blending(g);
    if let Some(ch) = l.children_mut() {
        *ch = art;
    }
    l.visible = !im.hidden.contains(g.id());
    im.note_guide_layer(g.id(), l.id);
    Importer::keep_imported_id(g.id(), im.labels.get(g.id()), &mut l);
    im.keep_data(g.id(), &mut l);
    im.keep_events(g.id(), &mut l);
    im.keep_foreign(g.id(), &mut l);
    Some(l)
}

/// SVG's initial `font-size` (`medium`) in user units.
pub(crate) const DEFAULT_FONT_SIZE: f64 = 12.0;

/// How lengths become points, from the root `<svg>`'s `width` / `height`.
///
/// With no physical root dimension, Legacy treats a pixel (and a unitless user unit) as a point.
/// Absolute lengths keep their physical size at 72 pt per inch: `font-size="12pt"` is 12 pt,
/// `1in` is 72 pt. A root size in
/// absolute units (`width="210mm"`) is that physical size, and its user units are CSS pixels of it
/// (96 per inch, 0.75 pt each), so a drawing without a `viewBox` keeps its proportions. With one
/// side absolute and the other not (`width="96pt" height="96"`), both are: the unitless side is
/// CSS pixels too, so the drawing isn't stretched (#1010). Standard sizing also uses CSS pixels
/// for roots without a physical size.
pub(super) struct RootUnits {
    /// Pixels per inch usvg (and the text pass) convert absolute lengths at.
    pub(super) dpi: f64,
    /// Points per user unit of the root, along both axes.
    pub(super) k: f64,
    /// Document units: those of the root `width` (pixels when it has none).
    pub(super) unit: Unit,
}

impl RootUnits {
    pub(super) fn of(root: XNode, sizing: ImportSizing) -> Self {
        let unit = |name: &str| root.attribute(name).and_then(|v| svgtypes::Length::from_str(v.trim()).ok()).map(|l| l.unit);
        use svgtypes::LengthUnit as U;
        let physical = |u: Option<U>| matches!(u, Some(U::In | U::Cm | U::Mm | U::Pt | U::Pc));
        let (w, h) = (unit("width"), unit("height"));
        let (dpi, k) = if sizing == ImportSizing::Standard || physical(w) || physical(h) {
            (CSS_PX_PER_IN, PT_PER_IN / CSS_PX_PER_IN)
        } else {
            (PT_PER_IN, 1.0)
        };
        let unit = match w {
            Some(U::Mm) => Unit::Millimeters,
            Some(U::Cm) => Unit::Centimeters,
            Some(U::In) => Unit::Inches,
            Some(U::Pt) => Unit::Points,
            Some(U::Pc) => Unit::Picas,
            _ => Unit::Pixels,
        };
        Self { dpi, k, unit }
    }

    /// The root's size in pixels at `self.dpi`, with attribute precision recovered where it
    /// agrees with usvg. The caller multiplies by `k` to get points: `172.8pt` gives 230.4 pixels
    /// at 96 DPI. With a usable `viewBox`, a side is an absolute length, a percentage of its size
    /// (100% when missing), or follows the other side by its aspect ratio when only one is given.
    /// A `width` or `height` that does not parse as a length counts as missing, as usvg treats it.
    /// An unusable `viewBox` is treated as absent. Without one, a missing or percentage side
    /// keeps both usvg values; otherwise, absolute sides can still be recovered independently.
    /// Each recovered side must be finite, round to a finite positive f32, and be within two f32
    /// steps of usvg's value. A side that fails this check or uses `em` or `ex` keeps usvg's value.
    pub(super) fn size(&self, root: XNode, usvg: usvg::Size) -> (f64, f64) {
        use svgtypes::LengthUnit as U;
        let length = |name: &str| root.attribute(name).and_then(|v| svgtypes::Length::from_str(v.trim()).ok());
        let absolute = |l: svgtypes::Length| match l.unit {
            U::None | U::Px => Some(l.number),
            U::In => Some(l.number * self.dpi),
            U::Cm => Some(l.number * self.dpi / 2.54),
            U::Mm => Some(l.number * self.dpi / 25.4),
            U::Pt => Some(l.number * self.dpi / 72.0),
            U::Pc => Some(l.number * self.dpi / 6.0),
            U::Em | U::Ex | U::Percent => None,
        };
        let view_box = root
            .attribute("viewBox")
            .and_then(|v| svgtypes::ViewBox::from_str(v).ok())
            // Use the same rectangle validation as usvg, including reconstructed size overflow.
            .filter(|b| usvg::NonZeroRect::from_xywh(b.x as f32, b.y as f32, b.w as f32, b.h as f32).is_some());
        let (w_attr, h_attr) = (length("width"), length("height"));
        let (w, h) = match view_box {
            Some(b) => {
                // Missing sides are 100%, and a percentage is of the viewBox.
                let side = |l: Option<svgtypes::Length>, full: f64| match l {
                    None => Some(full),
                    Some(l) if l.unit == U::Percent => Some(full * l.number / 100.0),
                    Some(l) => absolute(l),
                };
                let (w, h) = (side(w_attr, b.w), side(h_attr, b.h));
                // One side given: the other follows the viewBox's aspect ratio.
                match (w_attr, h_attr) {
                    (Some(_), None) => (w, w.map(|w| b.h * w / b.w)),
                    (None, Some(_)) => (h.map(|h| b.w * h / b.h), h),
                    _ => (w, h),
                }
            }
            None => {
                let percent = |l: Option<svgtypes::Length>| l.is_none_or(|l| l.unit == U::Percent);
                if percent(w_attr) || percent(h_attr) {
                    return (f64::from(usvg.width()), f64::from(usvg.height()));
                }
                (w_attr.and_then(absolute), h_attr.and_then(absolute))
            }
        };
        let agree = |exact: Option<f64>, single: f32| {
            exact
                .filter(|v| {
                    let rounded = *v as f32;
                    v.is_finite() && rounded.is_finite() && rounded > 0.0 && rounded.to_bits().abs_diff(single.to_bits()) <= 2
                })
                .unwrap_or(f64::from(single))
        };
        (agree(w, usvg.width()), agree(h, usvg.height()))
    }
}

/// The name of the layer that holds the root element's `background-color`.
const BACKGROUND: &str = "Background";

/// [`BACKGROUND`], numbered when one of `layers`, a sublayer in them (the groups `marked` too, which
/// [`promote_sublayers`] makes sublayers) or the layer one of `guides` names has that name: a guide
/// goes to the first layer of its name.
fn background_name(layers: &[Arc<Node>], marked: &HashSet<NodeId>, guides: &[SavedGuide]) -> String {
    fn add<'a>(layers: &'a [Arc<Node>], marked: &HashSet<NodeId>, taken: &mut HashSet<&'a str>) {
        for l in layers.iter().filter(|l| l.is_layer() || marked.contains(&l.id)) {
            taken.extend(l.name.as_deref());
            add(l.children().map_or(&[], Vec::as_slice), marked, taken);
        }
    }
    let mut taken: HashSet<&str> = guides.iter().filter_map(|g| g.layer.as_deref()).collect();
    add(layers, marked, &mut taken);
    let mut name = BACKGROUND.to_string();
    let mut n = 2;
    while taken.contains(name.as_str()) {
        name = format!("{BACKGROUND} {n}");
        n += 1;
    }
    name
}

/// Add a layer below those of `im`'s document for the root's `background`, under transform `ts`.
/// The layer's id; `None` when there is no background.
pub(super) fn add_background(im: &mut Importer, background: Option<Background>, ts: Affine, guides: &[SavedGuide]) -> Option<NodeId> {
    let path = im.path(background?.path, ts)?;
    let id = im.alloc_id()?;
    let preset = (im.doc.layers.len() % vectorcraft_doc::LAYER_COLORS.len()) as u8;
    let name = background_name(&im.doc.layers, &im.sublayer_groups, guides);
    let mut l = Node::layer(id, &name, LayerColor::Preset(preset));
    if let Some(ch) = l.children_mut() {
        ch.push(Arc::new(path));
    }
    im.doc.layers.insert(0, Arc::new(l));
    Some(id)
}

/// What usvg makes of the root element's `background-color`.
#[derive(Clone, Copy)]
pub(super) struct Background<'g> {
    /// The path it paints the color with.
    path: &'g usvg::Path,
    /// The group usvg makes of the art of a root set to isolate blending, above that path. A root
    /// isolates its background along with its art, so that art still blends with the color.
    pub(super) root: Option<&'g usvg::Group>,
}

/// The root element's [`Background`], and the art above it: usvg puts its path first in `top`, the
/// group of the root's art. None for a transparent color, which shows nothing. All of `top` when
/// the root has no such color: a path of the file's own can come first too.
pub(super) fn root_background<'g>(
    xml: &roxmltree::Document,
    top: &'g usvg::Group,
) -> Result<(Option<Background<'g>>, &'g [usvg::Node]), crate::SvgError> {
    let all = top.children();
    let Some((usvg::Node::Path(path), art)) = all.split_first() else { return Ok((None, all)) };
    if !path.id().is_empty() || path.stroke().is_some() {
        return Ok((None, all));
    }
    // usvg resolves the cascade, and which values are colors, on a root without any art.
    let style = super::prepass::root_style(xml, |name| matches!(name, "background-color" | "isolation"))?;
    let color = xml.root_element().attribute("background-color").map(crate::xml_escape).unwrap_or_default();
    if style.is_empty() && color.is_empty() {
        return Ok((None, all));
    }
    let probe = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1" background-color="{color}" style="{style}"/>"#);
    let probe = usvg::Tree::from_str(&probe, &usvg::Options::default()).map_err(|e| crate::SvgError::Parse(e.to_string()))?;
    // With a color, all is in one group, after the color's path.
    let [usvg::Node::Group(probe)] = probe.root().children() else { return Ok((None, all)) };
    let [usvg::Node::Path(_), root @ ..] = probe.children() else { return Ok((None, all)) };
    let root = match (root, art) {
        ([usvg::Node::Group(probed)], [usvg::Node::Group(root)]) if probed.isolate() => Some(&**root),
        _ => None,
    };
    Ok((path.fill().is_some_and(|f| f.opacity().get() > 0.0).then_some(Background { path, root }), art))
}

/// Root user units → viewport coordinates, including the root element's own transform.
/// A transform on a child art group belongs to the artwork, not to root metadata.
pub(super) fn root_mapping(xml: &roxmltree::Document, tree: &usvg::Tree, sizing: ImportSizing) -> Result<Affine, crate::SvgError> {
    #[cfg(test)]
    ROOT_MAPPINGS.set(ROOT_MAPPINGS.get() + 1);
    let root = xml.root_element();
    let viewport = root_viewport(root, tree.size());
    // Only the declarations that place root coordinates.
    let style = super::prepass::root_style(xml, |name| matches!(name, "transform" | "transform-origin" | "font" | "font-size"))?;
    if root.attribute("transform").is_none() && style.is_empty() {
        return Ok(viewport);
    }
    // Resolve geometry in an isolated root with one path. usvg owns both the cascade and
    // origin/length conversion; artwork groups and rendering suppression cannot affect it.
    // Preserve the initial viewport: with missing dimensions, usvg may replace tree.size()
    // with artwork bounds after resolving percentage origins. Those bounds are not the origin's base.
    let mut probe = String::from(r#"<svg xmlns="http://www.w3.org/2000/svg""#);
    for name in ["width", "height", "viewBox", "preserveAspectRatio", "transform", "transform-origin", "font-size"] {
        if let Some(value) = root.attribute(name) {
            probe.push_str(&format!(" {name}=\"{}\"", crate::xml_escape(value)));
        }
    }
    let prefix = probe;
    let probe = format!(r#"{prefix} style="{style}"><rect width="1" height="1"/></svg>"#);
    let opt = usvg::Options { dpi: RootUnits::of(root, sizing).dpi as f32, font_size: DEFAULT_FONT_SIZE as f32, ..usvg::Options::default() };
    let resolved = usvg::Tree::from_str(&probe, &opt).map_err(|e| crate::SvgError::Parse(e.to_string()))?;
    fn path_mapping(group: &usvg::Group) -> Option<Affine> {
        group.children().iter().find_map(|node| match node {
            usvg::Node::Path(path) => Some(super::convert::aff(path.abs_transform())),
            usvg::Node::Group(group) => path_mapping(group),
            _ => None,
        })
    }
    // usvg drops paths under a singular transform. Resolve the effective declaration,
    // then let two invertible probes recover its origin with the same length conversion.
    let style_xml = format!(r#"<svg style="{style}"/>"#);
    let style_xml = roxmltree::Document::parse(&style_xml).map_err(|e| crate::SvgError::Parse(e.to_string()))?;
    let mut transform = root.attribute("transform");
    let mut important = false;
    let mut origin_style = String::new();
    for declaration in simplecss::DeclarationTokenizer::from(style_xml.root_element().attribute("style").unwrap_or_default()) {
        if declaration.name == "transform" {
            // usvg keeps the first important declaration, or the last ordinary one.
            if !important {
                transform = Some(declaration.value);
                important = declaration.important;
            }
        } else {
            // Preserve origin/font declarations, but remove every transform so the probes
            // can replace even an important one. The decoded values need XML escaping again.
            let flag = if declaration.important { "!important" } else { "" };
            origin_style.push_str(&crate::xml_escape(&format!("{}:{}{flag};", declaration.name, declaration.value)));
        }
    }
    let Some(t) = transform.and_then(|v| svgtypes::Transform::from_str(v).ok()) else { return Ok(path_mapping(resolved.root()).unwrap_or(viewport)) };
    let t = usvg::Transform::from_row(t.a as f32, t.b as f32, t.c as f32, t.d as f32, t.e as f32, t.f as f32);
    if ![t.sx, t.ky, t.kx, t.sy, t.tx, t.ty].iter().all(|v| v.is_finite()) || f64::from(t.sx) * f64::from(t.sy) != f64::from(t.kx) * f64::from(t.ky) {
        return Ok(path_mapping(resolved.root()).unwrap_or(viewport));
    }
    let mapping = |scale| -> Result<Option<Affine>, crate::SvgError> {
        let probe = format!(r#"{prefix} style="{origin_style}transform:scale({scale})!important;"><rect width="1" height="1"/></svg>"#);
        let tree = usvg::Tree::from_str(&probe, &opt).map_err(|e| crate::SvgError::Parse(e.to_string()))?;
        Ok(path_mapping(tree.root()))
    };
    let (Some(identity), Some(doubled)) = (mapping(1)?, mapping(2)?) else { return Ok(viewport) };
    let [_, _, _, _, x, y] = identity.as_coeffs();
    let [_, _, _, _, dx, dy] = doubled.as_coeffs();
    let origin = identity.inverse() * craft_geom::Point::new(2.0 * x - dx, 2.0 * y - dy);
    Ok(identity * Affine::translate(origin.to_vec2()) * super::convert::aff(t) * Affine::translate(-origin.to_vec2()))
}

/// Root user units → viewport coordinates. Use the same f32 rectangle validation and
/// arithmetic as usvg, including rounded rectangle edges, so metadata and art share a mapping.
/// Missing or invalid view boxes use the viewport itself and therefore the identity mapping.
pub(super) fn root_viewport(root: XNode, size: usvg::Size) -> Affine {
    let rect = root
        .attribute("viewBox")
        .and_then(|v| svgtypes::ViewBox::from_str(v).ok())
        .and_then(|v| usvg::tiny_skia_path::NonZeroRect::from_xywh(v.x as f32, v.y as f32, v.w as f32, v.h as f32));
    let Some(rect) = rect else { return Affine::IDENTITY };
    let aspect = root.attribute("preserveAspectRatio").and_then(|v| svgtypes::AspectRatio::from_str(v).ok()).unwrap_or_default();
    use svgtypes::Align;
    let mut scale = [size.width() / rect.width(), size.height() / rect.height()];
    if aspect.align != Align::None {
        let uniform = if aspect.slice { scale[0].max(scale[1]) } else { scale[0].min(scale[1]) };
        scale = [uniform; 2];
    }
    let extra_x = size.width() - rect.width() * scale[0];
    let extra_y = size.height() - rect.height() * scale[1];
    let offset_x = match aspect.align {
        Align::XMidYMin | Align::XMidYMid | Align::XMidYMax => extra_x / 2.0,
        Align::XMaxYMin | Align::XMaxYMid | Align::XMaxYMax => extra_x,
        _ => 0.0,
    };
    let offset_y = match aspect.align {
        Align::XMinYMid | Align::XMidYMid | Align::XMaxYMid => extra_y / 2.0,
        Align::XMinYMax | Align::XMidYMax | Align::XMaxYMax => extra_y,
        _ => 0.0,
    };
    let tx = -rect.x() * scale[0] + offset_x;
    let ty = -rect.y() * scale[1] + offset_y;
    super::convert::aff(usvg::Transform::from_row(scale[0], 0.0, 0.0, scale[1], tx, ty))
}

/// `'id' (feA, feB)` for each filter: its id and the primitives it uses, for warnings.
pub(super) fn filter_names(filters: &[Arc<usvg::filter::Filter>]) -> String {
    use craft_svg::tree::usvg::filter::Kind as K;
    let names: Vec<String> = filters
        .iter()
        .map(|f| {
            let mut kinds: Vec<&str> = Vec::new();
            for p in f.primitives() {
                let k = match p.kind() {
                    K::Blend(_) => "feBlend",
                    K::ColorMatrix(_) => "feColorMatrix",
                    K::ComponentTransfer(_) => "feComponentTransfer",
                    K::Composite(_) => "feComposite",
                    K::ConvolveMatrix(_) => "feConvolveMatrix",
                    K::DiffuseLighting(_) => "feDiffuseLighting",
                    K::DisplacementMap(_) => "feDisplacementMap",
                    K::DropShadow(_) => "feDropShadow",
                    K::Flood(_) => "feFlood",
                    K::GaussianBlur(_) => "feGaussianBlur",
                    K::Image(_) => "feImage",
                    K::Merge(_) => "feMerge",
                    K::Morphology(_) => "feMorphology",
                    K::Offset(_) => "feOffset",
                    K::SpecularLighting(_) => "feSpecularLighting",
                    K::Tile(_) => "feTile",
                    K::Turbulence(_) => "feTurbulence",
                };
                if !kinds.contains(&k) {
                    kinds.push(k);
                }
            }
            let id = if f.id().is_empty() || made_up(f.id()) { String::new() } else { format!("'{}' ", f.id()) };
            format!("{id}({})", kinds.join(", "))
        })
        .collect();
    names.join(", ")
}

/// Inkscape's pages (`<inkscape:page>` in its `<sodipodi:namedview>`, in user units) as artboards
/// through `user` (user units → document points), named by their labels; `None` without any. Pages that
/// even an infinite canvas can't hold are left out, with a warning in `warnings`.
pub(super) fn inkscape_pages(xml: &roxmltree::Document, user: Affine, warnings: &mut Vec<String>) -> Option<Vec<vectorcraft_doc::Artboard>> {
    let mut far = 0;
    let num = |n: roxmltree::Node, a: &str| n.attribute(a).and_then(|v| v.trim().parse::<f64>().ok()).filter(|v| v.is_finite());
    let pages: Vec<vectorcraft_doc::Artboard> = xml
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "page" && n.tag_name().namespace() == Some(INKSCAPE))
        .filter_map(|p| {
            let (w, h) = (num(p, "width")?, num(p, "height")?);
            let (x, y) = (num(p, "x").unwrap_or(0.0), num(p, "y").unwrap_or(0.0));
            // Reject collapsed or out-of-range mapped boxes before they can replace the viewport.
            let r = user.transform_rect_bbox(Rect::new(x, y, x + w, y + h));
            if !(w > 0.0 && h > 0.0 && r.is_finite()) {
                return None;
            }
            let held = CanvasKind::Infinite.contains_rect(r);
            far += usize::from(!held);
            (held && r.width() > 0.0 && r.height() > 0.0).then_some((p, r))
        })
        .take(1000)
        .enumerate()
        .map(|(i, (p, r))| vectorcraft_doc::Artboard {
            id: i as u32 + 1,
            name: p.attribute((INKSCAPE, "label")).filter(|l| !l.trim().is_empty()).map_or_else(|| format!("Artboard {}", i + 1), str::to_string),
            rect: r,
            locked: false,
            show_center_mark: false,
            show_cross_hairs: false,
            show_video_safe_areas: false,
            video_ruler_pixel_aspect_ratio: 1.0,
            color: None,
            guide_label: None,
        })
        .collect();
    warnings.extend(BeyondCanvas { artboards: far, canvas: CanvasKind::Infinite, ..BeyondCanvas::default() }.notes());
    (!pages.is_empty()).then_some(pages)
}

/// The most ruler guides read from a file's settings for each chunk of the file (untrusted input).
const MAX_GUIDES: usize = 10_000;

/// A ruler guide our export kept in `<vectorcraft:settings>`: in document points, whether it was an
/// artboard guide, and its layer's name or number ([`GUIDE_LAYER`]).
pub(super) struct SavedGuide {
    vertical: bool,
    pos: f64,
    /// The angle of an angled guide ([`vectorcraft_doc::Guide::angle`]); 0 for the others.
    angle: f64,
    artboard: bool,
    pub(super) layer: Option<String>,
    pub(super) layer_mark: Option<String>,
    name: Option<String>,
    hidden: bool,
    locked: bool,
}

/// An angled guide of the settings (`orientation="angled"`, with `position` and `angle`), its line taken through `user`:
/// vertical, horizontal or angled as `user` turns it. None when `position` or `angle` is missing or not a finite number;
/// an error when `user` collapses the line. A position that rounding takes just past the limit of a canvas is at the limit.
fn angled_guide<'a, 'input>(g: XNode<'a, 'input>, user: Affine) -> Option<Result<(XNode<'a, 'input>, bool, f64, f64), ()>> {
    let number = |name| g.attribute(name)?.trim().parse::<f64>().ok().filter(|v| v.is_finite());
    let line = vectorcraft_doc::Guide { angle: number("angle")?, ..vectorcraft_doc::Guide::new(false, number("position")?) };
    let Some(mapped) = line.mapped(user) else { return Some(Err(())) };
    let rounded_past = |limit: f64| mapped.pos.abs() > limit && mapped.pos.abs() <= limit + 8.0 * (limit.next_up() - limit);
    let limit = [MAX_COORD, MAX_COORD_INFINITE].into_iter().find(|limit| rounded_past(*limit));
    let pos = limit.map_or(mapped.pos, |limit| limit.copysign(mapped.pos));
    Some(Ok((g, mapped.vertical, pos, mapped.angle)))
}

/// Settings must be in SVG or namespace-less metadata, matching usvg's accepted namespaces.
pub(super) fn settings_element<'a, 'input>(xml: &'a roxmltree::Document<'input>) -> Option<XNode<'a, 'input>> {
    xml.descendants().find(|n| {
        n.tag_name().namespace() == Some(crate::EDITING_NS)
            && n.tag_name().name() == "settings"
            && n.parent_element().is_some_and(|p| p.tag_name().name() == "metadata" && matches!(p.tag_name().namespace(), None | Some(super::SVG_NS)))
    })
}

/// The document units and ruler guides that Preserve Editing (`ExportOptions::preserve_editing`)
/// kept in a `<vectorcraft:settings>` element of `<metadata>`, the guides' positions taken through
/// `user` (user units → document points). `None` when the file has no such element. Unknown units
/// read as none, and guides with an unknown orientation or a position that is not finite are skipped.
/// Guides that even an infinite canvas can't hold are skipped with a warning. Root transforms can swap
/// guide axes; diagonal or collapsed guides are skipped with a warning. An angled guide
/// ([`angled_guide`]) keeps its line through any root transform that does not collapse it. Only the first [`MAX_GUIDES`] valid guides are kept, and a warning in `warnings`
/// says so when more were left out.
pub(super) fn saved_settings(xml: &roxmltree::Document, user: Affine, warnings: &mut Vec<String>) -> Option<(Option<Unit>, Vec<SavedGuide>)> {
    let el = settings_element(xml)?;
    let units = el.attribute("units").and_then(Unit::named);
    let valid = el.children().filter(|n| n.tag_name().namespace() == Some(crate::EDITING_NS) && n.tag_name().name() == "guide").filter_map(|g| {
        let vertical = match g.attribute("orientation")? {
            "vertical" => true,
            "horizontal" => false,
            "angled" => return angled_guide(g, user),
            _ => return None,
        };
        let at = g.attribute("position")?.trim().parse::<f64>().ok().filter(|v| v.is_finite())?;
        let [a, b, c, d, ..] = user.as_coeffs();
        let (dx, dy) = if vertical { (c, d) } else { (a, b) };
        // Scale the quarter-turn rounding allowance by each output coordinate's mapping,
        // not the guide's length: a nonuniform viewport can amplify its tiny off-axis residue.
        let tolerance_x = a.hypot(c) * 16.0 * f64::EPSILON;
        let tolerance_y = b.hypot(d) * 16.0 * f64::EPSILON;
        let mapped_vertical = if dx.abs() <= tolerance_x && dy.abs() > tolerance_y {
            true
        } else if dy.abs() <= tolerance_y && dx.abs() > tolerance_x {
            false
        } else {
            return Some(Err(()));
        };
        let p = user * if vertical { craft_geom::Point::new(at, 0.0) } else { craft_geom::Point::new(0.0, at) };
        let vertical = mapped_vertical;
        let pos = if vertical { p.x } else { p.y };
        pos.is_finite().then_some(Ok((g, vertical, pos, 0.0)))
    });
    let (mut guides, most) = (Vec::new(), crate::chunks::count(MAX_GUIDES));
    let (mut truncated, mut skipped_direction, mut far) = (false, false, 0);
    for entry in valid {
        match entry {
            Err(()) => skipped_direction = true,
            Ok((_, _, pos, _)) if pos.abs() > MAX_COORD_INFINITE => far += 1,
            Ok((g, vertical, pos, angle)) => {
                if guides.len() == most {
                    truncated = true;
                } else {
                    guides.push(SavedGuide {
                        vertical,
                        pos,
                        angle,
                        artboard: g.attribute("artboard") == Some("true"),
                        layer: g.attribute("layer").map(str::to_string),
                        layer_mark: g.attribute("layer-mark").map(str::to_string),
                        name: g.attribute("name").map(str::to_string),
                        hidden: g.attribute("hidden") == Some("true"),
                        locked: g.attribute("locked") == Some("true"),
                    });
                }
            }
        }
    }
    warnings.extend(BeyondCanvas { guides: far, canvas: CanvasKind::Infinite, ..BeyondCanvas::default() }.notes());
    if truncated {
        warnings.push(format!("Only the first {most} valid ruler guides in the SVG settings were imported; additional guides were left out."));
    }
    if skipped_direction {
        warnings.push("Ruler guides that the root transform makes diagonal or collapses were left out.".into());
    }
    Some((units, guides))
}

/// Give `doc` the units and guides of [`saved_settings`]: an artboard guide goes to the first
/// artboard (the file holds one), and a guide goes on the layer with its number (`marked`, by
/// [`GUIDE_LAYER`]), else on the first layer, depth first, named as its layer was, else on the
/// default layer of the file's own: the topmost one, not `background` (the layer of
/// [`add_background`]), when all of them are hidden. The layers are walked once to index their names
/// and once to attach the guides, however many guides there are.
pub(super) fn apply_settings(
    doc: &mut vectorcraft_doc::Document,
    (units, guides): (Option<Unit>, Vec<SavedGuide>),
    background: Option<NodeId>,
    marked: &HashMap<String, NodeId>,
) {
    if let Some(u) = units {
        doc.units = u;
    }
    if guides.is_empty() {
        return;
    }
    let board = doc.artboards.first().map(|a| a.id);
    let (mut layers, mut present) = (HashMap::new(), HashSet::new());
    index_layer_names(&doc.layers, &mut layers, &mut present);
    let own = doc.default_layer().filter(|id| Some(*id) != background).or_else(|| doc.layers.last().map(|l| l.id));
    let home = own.unwrap_or_else(|| doc.add_layer(None));
    let mut by_layer: HashMap<NodeId, Vec<Arc<Node>>> = HashMap::new();
    for g in guides {
        // A marked element that is no layer in the document takes no guide.
        let by_mark = g.layer_mark.as_deref().and_then(|mark| marked.get(mark).copied()).filter(|id| present.contains(id));
        let layer = by_mark.or_else(|| g.layer.as_deref().and_then(|name| layers.get(name).copied())).unwrap_or(home);
        let mut node = Node::new(
            doc.alloc_id(),
            NodeKind::RulerGuide { vertical: g.vertical, pos: g.pos, angle: g.angle, artboard: board.filter(|_| g.artboard) },
        );
        node.name = g.name;
        node.visible = !g.hidden;
        node.locked = g.locked;
        by_layer.entry(layer).or_default().push(Arc::new(node));
    }
    attach_guides(&mut doc.layers, &mut by_layer);
}

#[cfg(test)]
thread_local! {
    static ROOT_MAPPINGS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The layers [`index_layer_names`] and [`attach_guides`] visited on this thread.
    static LAYER_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Append each layer's guides in `by_layer` to its children, in one depth-first walk that stops
/// once every guide has its layer.
fn attach_guides(layers: &mut [Arc<Node>], by_layer: &mut HashMap<NodeId, Vec<Arc<Node>>>) {
    for layer in layers {
        if by_layer.is_empty() {
            return;
        }
        if !layer.is_layer() {
            continue;
        }
        #[cfg(test)]
        LAYER_VISITS.set(LAYER_VISITS.get() + 1);
        let layer = Arc::make_mut(layer);
        let NodeKind::Layer { children, .. } = &mut layer.kind else { continue };
        if let Some(guides) = by_layer.remove(&layer.id) {
            children.extend(guides);
        }
        attach_guides(children, by_layer);
    }
}

/// Index layers once, retaining the first depth-first match for duplicate names. `present` gets the id
/// of each.
fn index_layer_names(layers: &[Arc<Node>], ids: &mut HashMap<String, NodeId>, present: &mut HashSet<NodeId>) {
    for layer in layers {
        let NodeKind::Layer { children, .. } = &layer.kind else { continue };
        #[cfg(test)]
        LAYER_VISITS.set(LAYER_VISITS.get() + 1);
        present.insert(layer.id);
        if let Some(name) = &layer.name {
            ids.entry(name.clone()).or_insert(layer.id);
        }
        index_layer_names(children, ids, present);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Root geometry is only resolved for metadata that has coordinates to place.
    #[test]
    fn root_mapping_is_only_resolved_for_coordinates() {
        for (metadata, expected) in [
            ("", 0),
            (r#"<metadata><vc:settings units="inches"/></metadata>"#, 0),
            (r#"<app:metadata xmlns:app="urn:example"><vc:settings><vc:guide orientation="vertical" position="1"/></vc:settings></app:metadata>"#, 0),
            (r#"<metadata><vc:settings><vc:guide orientation="vertical" position="1"/></vc:settings></metadata>"#, 1),
            (r#"<i:page xmlns:i="http://www.inkscape.org/namespaces/inkscape" width="10" height="10"/>"#, 1),
        ] {
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:vc="urn:vectorcraft:editing" width="100" height="100" transform="invalid">{metadata}<rect width="10" height="10"/></svg>"#
            );
            ROOT_MAPPINGS.set(0);
            crate::import::import(&svg, &crate::ImportOptions::default(), super::super::MAX_NODES).unwrap();
            assert_eq!(ROOT_MAPPINGS.get(), expected, "{metadata}");
        }
    }

    fn guide(layer: Option<String>, pos: f64) -> SavedGuide {
        SavedGuide { vertical: true, pos, angle: 0.0, artboard: false, layer, layer_mark: None, name: None, hidden: false, locked: false }
    }

    /// Many guides on many layers: each guide lands on its named layer, a duplicate name means
    /// the first layer depth first, and the layers are walked a bounded number of times (once to
    /// index, once to attach) rather than once per guide.
    #[test]
    fn guides_attach_in_one_walk_of_the_layers() {
        const LAYERS: usize = 200;
        const GUIDES: usize = 4_000;
        let mut doc = vectorcraft_doc::Document::new(100.0, 100.0);
        let top: Vec<NodeId> = (0..LAYERS).map(|i| doc.add_layer(Some(&format!("L{i}")))).collect();
        // A sublayer named like a later top-level layer comes first depth first.
        let nested = doc.alloc_id();
        doc.insert(Some(top[0]), usize::MAX, Node::layer(nested, "Inner", vectorcraft_doc::LayerColor::Preset(0))).expect("sublayer");
        let duplicate = doc.add_layer(Some("Inner"));
        // The document's own first layer, the named layers, the sublayer and the duplicate.
        let total = LAYERS + 3;
        assert_eq!(doc.layers.len(), LAYERS + 2);
        let guides: Vec<_> =
            (0..GUIDES).map(|i| guide(Some(if i % 2 == 0 { format!("L{}", i % LAYERS) } else { "Inner".into() }), i as f64)).collect();
        LAYER_VISITS.set(0);
        apply_settings(&mut doc, (None, guides), None, &HashMap::new());
        let visits = LAYER_VISITS.get();
        assert!(visits <= 2 * total, "{visits} layer visits for {total} layers and {GUIDES} guides");
        let all = doc.ruler_guides();
        assert_eq!(all.len(), GUIDES);
        assert!(all.iter().all(|g| g.layer != Some(duplicate)), "a duplicate name goes to the first layer depth first");
        assert_eq!(all.iter().filter(|g| g.layer == Some(nested)).count(), GUIDES / 2);
        assert!(all.iter().filter(|g| g.layer != Some(nested)).all(|g| g.layer == Some(top[(g.pos as usize) % LAYERS])));
    }

    fn size(svg: &str, usvg: (f32, f32)) -> (f64, f64) {
        let xml = roxmltree::Document::parse(svg).unwrap();
        let root = xml.root_element();
        RootUnits::of(root, ImportSizing::Legacy).size(root, usvg::Size::from_wh(usvg.0, usvg.1).unwrap())
    }

    #[test]
    fn root_size_keeps_usvgs_value_when_the_attributes_disagree() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="172.8" height="100.1"/>"#;
        assert_eq!(size(svg, (172.8, 100.1)), (172.8, 100.1));
        let (w, h) = (172.8_f32, 100.1_f32);
        let two = (f32::from_bits(w.to_bits() + 2), f32::from_bits(h.to_bits() + 2));
        assert_eq!(size(svg, two), (172.8, 100.1));
        let three = (f32::from_bits(w.to_bits() + 3), f32::from_bits(h.to_bits() + 3));
        assert_eq!(size(svg, three), (f64::from(three.0), f64::from(three.1)));
        // usvg resolved another size (its fallback from the art's bounds, say): its value stands.
        assert_eq!(size(svg, (100.0, 100.0)), (100.0, 100.0));
        // Overflow and zero stay usvg's even one step away; the other side is recovered.
        let overflow = r#"<svg xmlns="http://www.w3.org/2000/svg" width="1e39" height="100.1"/>"#;
        assert_eq!(size(overflow, (f32::MAX, 100.1_f32)), (f64::from(f32::MAX), 100.1));
        let zero = r#"<svg xmlns="http://www.w3.org/2000/svg" width="1e-50" height="100.1"/>"#;
        assert_eq!(size(zero, (f32::from_bits(1), 100.1_f32)), (f64::from(f32::from_bits(1)), 100.1));
        // A viewBox whose origin single precision cannot hold is one usvg drops.
        let far = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="1e100 0 100.00001 100.00001"/>"#;
        assert_eq!(size(far, (100.0, 100.0)), (100.0, 100.0));
        // So is one whose width vanishes in single precision next to its origin.
        let flat = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="1e20 0 100.00001 100.00001"/>"#;
        assert_eq!(size(flat, (100.0, 100.0)), (100.0, 100.0));
        // Without a viewBox, a percentage side sizes the root from the art: both sides stay usvg's.
        let part = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100.00001" height="100%"/>"#;
        assert_eq!(size(part, (100.0, 100.0)), (100.0, 100.0));
    }
}
