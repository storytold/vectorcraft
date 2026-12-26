//! Image maps of raster exports (JPEG Options → Image Map): the objects with a URL (Attributes
//! panel) as clickable areas of the exported image, written beside it as a client-side map (an
//! HTML page with `<map>`/`<area>`) or a server-side map (an NCSA `.map` file).

use std::fmt::Write as _;

use craft_geom::Rect;
use kurbo::{PathEl, Shape};
use vectorcraft_doc::{Document, ImageMap, Node, NodeKind, SymbolBoxes};

/// Where the image map goes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MapKind {
    #[default]
    None,
    /// An HTML page showing the image with a `<map>` (`.html`).
    Client,
    /// An NCSA map file for the web server (`.map`).
    Server,
}

impl MapKind {
    pub fn from_id(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "none" => Some(MapKind::None),
            "client" | "clientside" | "client-side" => Some(MapKind::Client),
            "server" | "serverside" | "server-side" => Some(MapKind::Server),
            _ => None,
        }
    }

    pub fn ext(self) -> &'static str {
        match self {
            MapKind::Server => "map",
            _ => "html",
        }
    }
}

/// The shape of a clickable area, in image pixels.
#[derive(Clone, Debug, PartialEq)]
enum Outline {
    Rect([i64; 4]),
    Poly(Vec<[i64; 2]>),
}

#[derive(Clone, Debug, PartialEq)]
struct Area {
    shape: Outline,
    href: String,
    alt: String,
}

/// The image map of one exported image, written next to it.
#[derive(Clone, Debug, PartialEq)]
pub struct Map {
    pub kind: MapKind,
    /// The image it belongs to (an index into the export's files).
    pub file: usize,
    width: u32,
    height: u32,
    /// Topmost first: the first area under the pointer wins.
    areas: Vec<Area>,
}

/// The warning for the areas [`build`] leaves out because of their URL ([`may_link`]).
pub const LINKS_LEFT_OUT: &str = "links to javascript:, vbscript:, data: and file: URLs were left out of the image map";

/// The areas of the visible objects of `doc` with a URL and an Image Map shape that `region`
/// (exported at `scale` pixels per point) shows. `None` when there are none. The second value:
/// `region` shows objects whose URL an image map doesn't link to ([`may_link`]), left out of it.
pub fn build(doc: &Document, region: Rect, scale: f64, kind: MapKind, file: usize) -> (Option<Map>, bool) {
    if kind == MapKind::None {
        return (None, false);
    }
    let (mut areas, mut left_out) = (vec![], false);
    let symbols = doc.symbol_boxes();
    for l in &doc.layers {
        collect(l, region, scale, &symbols, &mut areas, &mut left_out);
    }
    areas.reverse();
    let (width, height) = vectorcraft_render::region_pixels(region, scale);
    ((!areas.is_empty()).then_some(Map { kind, file, width, height, areas }), left_out)
}

/// Does an image map link to `url`? Every URL, relative ones (`page.html`, `#part`) included, except
/// `javascript:`, `vbscript:`, `data:` and `file:` ones: a URL can come from an imported file. The scheme is read as a browser reads it from the written page: without
/// control characters ([`attr`] drops them) and leading spaces, in any case.
fn may_link(url: &str) -> bool {
    let url: String = url.chars().filter(|c| !c.is_control()).collect();
    let scheme = url.trim_start_matches(' ').split_once(':').map_or("", |(s, _)| s);
    !["javascript", "vbscript", "data", "file"].iter().any(|k| scheme.eq_ignore_ascii_case(k))
}

/// Whether `doc` has a visible object with a URL and an Image Map shape, of which [`build`] makes an
/// area in an export of one of `regions`; without `regions`, anywhere in the document and with any
/// URL, as a step before the export can still change it.
#[cfg(not(target_arch = "wasm32"))]
pub fn has_areas(doc: &Document, regions: Option<&[Rect]>) -> bool {
    let symbols = doc.symbol_boxes();
    doc.layers.iter().any(|l| any_area(l, regions, &symbols))
}

/// Whether `n` or an object in it is one that [`has_areas`] looks for, measured as [`collect`]
/// measures it.
#[cfg(not(target_arch = "wasm32"))]
fn any_area(n: &Node, regions: Option<&[Rect]>, symbols: &SymbolBoxes) -> bool {
    if !n.visible || matches!(n.kind, NodeKind::Layer { template: true, .. }) {
        return false;
    }
    let shown = || regions.is_none_or(|regions| n.visual_bounds_with(symbols).is_some_and(|b| regions.iter().any(|region| b.overlaps(*region))));
    (mapped(n).is_some_and(|(url, _)| regions.is_none() || may_link(url)) && shown())
        || n.children().into_iter().flatten().any(|c| any_area(c, regions, symbols))
}

/// The URL and the Image Map shape of `n`, when it has both.
fn mapped(n: &Node) -> Option<(&str, ImageMap)> {
    let shape = n.extras().attrs.as_deref()?.image_map;
    n.url().filter(|_| shape != ImageMap::None).map(|url| (url, shape))
}

/// Adds the areas of `n` and the objects in it to `out`, in paint order. An area covers the object's
/// visual bounds, with symbol instances measured by their symbol's art from `symbols`. An object
/// whose URL a map doesn't link to ([`may_link`]) adds none and sets `left_out`.
fn collect(n: &Node, region: Rect, scale: f64, symbols: &SymbolBoxes, out: &mut Vec<Area>, left_out: &mut bool) {
    if !n.visible || matches!(n.kind, NodeKind::Layer { template: true, .. }) {
        return;
    }
    let px = |x: f64, y: f64| [((x - region.x0) * scale).round() as i64, ((y - region.y0) * scale).round() as i64];
    if let Some((href, shape)) = mapped(n)
        && let Some(b) = n.visual_bounds_with(symbols).filter(|b| b.overlaps(region))
    {
        if may_link(href) {
            let outline = match (&n.kind, shape) {
                (NodeKind::Path { path, .. }, ImageMap::Polygon) => {
                    polygon(&path.to_bezpath(), 0.5 / scale).map(|pts| pts.into_iter().map(|p| px(p.x, p.y)).collect())
                }
                _ => None,
            };
            let shape = match outline {
                Some(pts) => Outline::Poly(pts),
                None => {
                    let ([x0, y0], [x1, y1]) = (px(b.x0, b.y0), px(b.x1, b.y1));
                    Outline::Rect([x0, y0, x1, y1])
                }
            };
            out.push(Area { shape, href: href.to_string(), alt: n.name.clone().unwrap_or_default() });
        } else {
            *left_out = true;
        }
    }
    for c in n.children().into_iter().flatten() {
        collect(c, region, scale, symbols, out, left_out);
    }
}

/// The first subpath of `path` as straight segments within `tolerance` (at least three points).
fn polygon(path: &kurbo::BezPath, tolerance: f64) -> Option<Vec<kurbo::Point>> {
    let mut pts = vec![];
    let mut done = false;
    kurbo::flatten(path.path_elements(tolerance), tolerance, |el| match el {
        _ if done => {}
        PathEl::MoveTo(p) if pts.is_empty() => pts.push(p),
        PathEl::LineTo(p) => pts.push(p),
        PathEl::ClosePath | PathEl::MoveTo(_) => done = true,
        _ => {}
    });
    pts.dedup();
    if pts.len() > 1 && pts.first() == pts.last() {
        pts.pop();
    }
    (pts.len() >= 3).then_some(pts)
}

/// Escape text for an HTML attribute (or element text).
pub(crate) fn attr(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).fold(String::with_capacity(s.len()), |mut o, c| {
        match c {
            '&' => o.push_str("&amp;"),
            '"' => o.push_str("&quot;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            c => o.push(c),
        }
        o
    })
}

impl Map {
    /// The map file's text for an image named `image` (its file name).
    pub fn text(&self, image: &str) -> String {
        let join = |pts: &[[i64; 2]], sep: &str| pts.iter().map(|[x, y]| format!("{x},{y}")).collect::<Vec<_>>().join(sep);
        let mut out = String::new();
        match self.kind {
            MapKind::Server => {
                for a in &self.areas {
                    // NCSA format: no spaces inside a URL.
                    let href = a.href.replace(char::is_whitespace, "%20");
                    let _ = match &a.shape {
                        Outline::Rect([x0, y0, x1, y1]) => writeln!(out, "rect {href} {x0},{y0} {x1},{y1}"),
                        Outline::Poly(pts) => writeln!(out, "poly {href} {}", join(pts, " ")),
                    };
                }
            }
            _ => {
                let name = attr(std::path::Path::new(image).file_stem().map_or("image".into(), |s| s.to_string_lossy()).as_ref());
                let _ = writeln!(out, "<!DOCTYPE html>\n<html>\n<head>\n<meta charset=\"utf-8\">\n<title>{name}</title>\n</head>\n<body>");
                let _ =
                    writeln!(out, "<img src=\"{}\" width=\"{}\" height=\"{}\" usemap=\"#{name}\" alt=\"\">", attr(image), self.width, self.height);
                let _ = writeln!(out, "<map name=\"{name}\">");
                for a in &self.areas {
                    let (shape, coords) = match &a.shape {
                        Outline::Rect(r) => ("rect", r.map(|v| v.to_string()).join(",")),
                        Outline::Poly(pts) => ("poly", join(pts, ",")),
                    };
                    let _ = writeln!(out, "<area shape=\"{shape}\" coords=\"{coords}\" href=\"{}\" alt=\"{}\">", attr(&a.href), attr(&a.alt));
                }
                out.push_str("</map>\n</body>\n</html>\n");
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::may_link;

    #[test]
    fn a_scheme_is_read_as_the_written_page_gives_it() {
        for refused in ["javascript:x", "  JAVASCRIPT:x", "\u{1} javascript:x", "java\u{80}scr\nipt:x", "Data:,x", "file:x"] {
            assert!(!may_link(refused), "{refused:?}");
        }
        for linked in ["https://example.com/", "tel:123", "//example.com/", "javascript.html", "./file:x", "#data:x", "?javascript:x"] {
            assert!(may_link(linked), "{linked:?}");
        }
    }
}
