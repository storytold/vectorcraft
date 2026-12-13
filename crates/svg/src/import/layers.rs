use super::convert::made_up;
use super::importer::{CSS_PX_PER_IN, PT_PER_IN};
use super::{Affine, Arc, FromStr, HashSet, Node, NodeId, NodeKind, Rect, Unit, XNode, roxmltree};
use crate::ImportSizing;
use craft_svg::tree::usvg;

/// What marks a nested `<g>` as a sublayer rather than a group: our export writes it on the layers
/// it writes inside layers. (Inkscape's `inkscape:groupmode="layer"` counts too.)
pub(crate) const SUBLAYER: &str = "data-vc-layer";

/// The Inkscape namespace (its layers and their labels).
pub(super) const INKSCAPE: &str = "http://www.inkscape.org/namespaces/inkscape";

/// The layer name on root element `root` (`<svg id="Main">`, or its `data-name`), as exports of
/// one-layer documents write it. An Inkscape root's id (`svg8`) is one Inkscape made up, not a name.
pub(super) fn root_layer_name(root: XNode) -> Option<String> {
    let id = root.attribute("id").filter(|_| root.attribute((INKSCAPE, "version")).is_none());
    root.attribute("data-name").or(id).map(str::trim).filter(|n| !n.is_empty()).map(str::to_string)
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

/// Is element `g` a `<g>` marked as a layer ([`SUBLAYER`])? Only one with an id counts: the id (or
/// the label beside it) is its name.
pub(super) fn marked_layer(g: XNode) -> bool {
    g.tag_name().name() == "g"
        && g.attribute("id").is_some_and(|id| !id.is_empty())
        && (g.has_attribute(SUBLAYER) || g.attribute((INKSCAPE, "groupmode")) == Some("layer"))
}

/// Turn the groups made of elements marked as layers (`marked`, see [`marked_layer`]) right inside
/// layer `l` into its sublayers, in its colour, and theirs in turn. A marked group anywhere else
/// (in a group, a mask, a symbol) stays a group: only layers hold layers.
pub(super) fn promote_sublayers(l: &mut Node, marked: &HashSet<NodeId>) {
    let NodeKind::Layer { color, children, .. } = &mut l.kind else { return };
    let color = *color;
    for c in children.iter_mut().filter(|c| marked.contains(&c.id)) {
        let c = Arc::make_mut(c);
        let NodeKind::Group { children, clip } = &mut c.kind else { continue };
        let mut sub = Node::layer(c.id, "", color);
        sub.set_clips(*clip);
        if let Some(ch) = sub.children_mut() {
            *ch = std::mem::take(children);
        }
        c.kind = sub.kind;
        promote_sublayers(c, marked);
    }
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
/// through `user` (user units → document points), named by their labels; `None` without any.
pub(super) fn inkscape_pages(xml: &roxmltree::Document, user: Affine) -> Option<Vec<vectorcraft_doc::Artboard>> {
    let num = |n: roxmltree::Node, a: &str| n.attribute(a).and_then(|v| v.trim().parse::<f64>().ok()).filter(|v| v.is_finite());
    let pages: Vec<vectorcraft_doc::Artboard> = xml
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "page" && n.tag_name().namespace() == Some(INKSCAPE))
        .filter_map(|p| {
            let (w, h) = (num(p, "width")?, num(p, "height")?);
            let (x, y) = (num(p, "x").unwrap_or(0.0), num(p, "y").unwrap_or(0.0));
            // A box too large to add up or to place (1e308 wide) is no page.
            let r = user.transform_rect_bbox(Rect::new(x, y, x + w, y + h));
            (w > 0.0 && h > 0.0 && r.is_finite()).then_some((p, r))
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
    (!pages.is_empty()).then_some(pages)
}

#[cfg(test)]
mod tests {
    use super::*;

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
