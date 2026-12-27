//! Image maps of raster exports (JPEG Options → Image Map): the objects with a URL (Attributes
//! panel) as clickable areas of the exported image, written beside it as a client-side map (an
//! HTML page with `<map>`/`<area>`) or a server-side map (an NCSA `.map` file).

use std::fmt::Write as _;

use craft_geom::{PathData, Rect, SubPath};
use kurbo::{PathEl, Shape};
use vectorcraft_doc::stroke_geometry::aligned_width;
use vectorcraft_doc::{Document, ImageMap, Node, NodeKind, StrokeAlign, StrokeLayer, SymbolBoxes};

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
/// visual bounds, with symbol instances measured by their symbol's art from `symbols`, or with the
/// Polygon shape each of its outlines ([`polygons`]). An object whose URL a map doesn't link to
/// ([`may_link`]) adds none and sets `left_out`.
fn collect(n: &Node, region: Rect, scale: f64, symbols: &SymbolBoxes, out: &mut Vec<Area>, left_out: &mut bool) {
    if !n.visible || matches!(n.kind, NodeKind::Layer { template: true, .. }) {
        return;
    }
    let px = |x: f64, y: f64| [((x - region.x0) * scale).round() as i64, ((y - region.y0) * scale).round() as i64];
    if let Some((href, shape)) = mapped(n)
        && let Some(b) = n.visual_bounds_with(symbols).filter(|b| b.overlaps(region))
    {
        if may_link(href) {
            let mut outlines = vec![];
            let outlined = shape == ImageMap::Polygon && polygons(n, region, 0.5 / scale, &[], 0, &mut outlines);
            // Where the image shows only strokes, no outline is in it.
            let shapes: Vec<Outline> = if outlined && !outlines.is_empty() {
                outlines.into_iter().map(|pts| Outline::Poly(pts.into_iter().map(|p| px(p.x, p.y)).collect())).collect()
            } else {
                let ([x0, y0], [x1, y1]) = (px(b.x0, b.y0), px(b.x1, b.y1));
                vec![Outline::Rect([x0, y0, x1, y1])]
            };
            let alt = n.name.clone().unwrap_or_default();
            out.extend(shapes.into_iter().map(|shape| Area { shape, href: href.to_string(), alt: alt.clone() }));
        } else {
            *left_out = true;
        }
    }
    for c in n.children().into_iter().flatten() {
        collect(c, region, scale, symbols, out, left_out);
    }
}

/// The most polygons one object makes; the area of an object with more is a rectangle.
const MAX_POLYGONS: usize = 64;

/// What the whole path that a stroke draws along decides about the stroke on each of its subpaths.
#[derive(Clone, Copy)]
struct Whole {
    closed: bool,
    /// The numbers of the subpaths that the start and the end arrowhead are on. A closed one gets none.
    heads: [Option<usize>; 2],
}

impl Whole {
    /// Of `n`, a path or a compound path. `None` for a group: its strokes draw along each object in it on
    /// its own.
    fn of(s: &StrokeLayer, n: &Node) -> Option<Self> {
        let paths: Vec<&PathData> = match &n.kind {
            NodeKind::Path { path, .. } => vec![path],
            NodeKind::Compound { children, .. } => children.iter().filter_map(|c| c.path_data()).collect(),
            _ => return None,
        };
        let numbered = || paths.iter().flat_map(|path| &path.subpaths).filter(|sp| is_numbered(sp));
        let open = |i: &usize| numbered().nth(*i).is_some_and(|sp| !sp.closed);
        let start = s.start_arrow.as_ref().map(|_| 0);
        let end = s.end_arrow.as_ref().map(|_| s.end_arrow_index(numbered().count()));
        // The last subpath ends the whole.
        let last = paths.iter().rev().flat_map(|path| path.subpaths.iter().rev()).find(|sp| !sp.anchors.is_empty());
        Some(Self { closed: last.is_some_and(|sp| sp.closed), heads: [start.filter(open), end.filter(open)] })
    }
}

/// Does `sp` count among the subpaths that arrowheads are placed by? An open lone anchor doesn't.
fn is_numbered(sp: &SubPath) -> bool {
    sp.anchors.len() > usize::from(!sp.closed)
}

/// Adds the distinct polygon outlines in `region` from a path, the paths in a compound path or group,
/// or the clipping path of a clip group. `around` holds the strokes of the enclosing objects that draw
/// along these paths, each with the [`Whole`] of a compound path around them, whose paths a stroke draws
/// along as one. `before` counts the subpaths of that compound path before these. Subpaths without an area
/// are skipped unless stroked. Returns `false` for one of them whose stroke `region` shows, a path without
/// a drawn subpath, an unsupported object, or more than [`MAX_POLYGONS`] outlines. The caller uses bounds
/// on failure or when no outlines are added.
fn polygons<'a>(
    n: &'a Node,
    region: Rect,
    tolerance: f64,
    around: &[(&'a StrokeLayer, Option<Whole>)],
    before: usize,
    all: &mut Vec<Vec<kurbo::Point>>,
) -> bool {
    let own = n.appearance.painted_strokes().filter(|s| s.width > 0.0 && s.opacity > 0.0);
    let strokes = around.iter().copied().chain(own.map(|s| (s, None)));
    let strokes: Vec<(&StrokeLayer, Option<Whole>)> = strokes.map(|(s, whole)| (s, whole.or_else(|| Whole::of(s, n)))).collect();
    match &n.kind {
        NodeKind::Path { path, .. } => {
            let outlines = subpaths(&path.to_bezpath(), tolerance);
            if outlines.is_empty() {
                return false;
            }
            for (i, mut pts, closed) in outlines {
                let Some(b) = bounds(&pts) else { continue };
                if on_a_line(&pts) {
                    if !strokes.is_empty() {
                        let line = polyline(&pts, closed);
                        // Overlap includes bounds with zero width or height.
                        let shows = |(s, whole): &(&StrokeLayer, Option<Whole>)| {
                            whole.is_some_and(|whole| stroke_box(s, &line, b, whole, before + i).overlaps(region))
                        };
                        if strokes.iter().any(shows) {
                            return false;
                        }
                    }
                    continue;
                }
                if pts.first() == pts.last() {
                    pts.pop();
                }
                if b.overlaps(region) && !all.contains(&pts) {
                    all.push(pts);
                }
                if all.len() > MAX_POLYGONS {
                    return false;
                }
            }
            true
        }
        NodeKind::Group { children, clip: true } => children.first().is_some_and(|clip| polygons(clip, region, tolerance, &strokes, 0, all)),
        NodeKind::Group { .. } => n.drawn_children().all(|c| polygons(c, region, tolerance, &strokes, 0, all)),
        NodeKind::Compound { .. } => {
            let mut before = 0;
            n.drawn_children().all(|c| {
                let outlined = polygons(c, region, tolerance, &strokes, before, all);
                before += c.path_data().map_or(0, |path| path.subpaths.iter().filter(|sp| is_numbered(sp)).count());
                outlined
            })
        }
        _ => false,
    }
}

/// How far (pt) a point may be from a line and still count as on it.
const ON_LINE: f64 = 1e-6;

/// Do `pts` lie on one line, or in one point, so that they outline no area?
fn on_a_line(pts: &[kurbo::Point]) -> bool {
    let Some(first) = pts.first() else { return true };
    let far = pts.iter().map(|p| *p - *first).fold(kurbo::Vec2::ZERO, |far, v| if v.hypot2() > far.hypot2() { v } else { far });
    let length = far.hypot();
    pts.iter().all(|p| far.cross(*p - *first).abs() <= ON_LINE * length)
}

/// The box that stroke `s` paints along `line`, subpath `number` of the path `whole`, with bounds `b`. It
/// covers the line at its whole length, and the reach of the arrowheads that this subpath has. When the
/// whole path is closed, an outside stroke is drawn twice as wide along every subpath, open ones too, and
/// cut to the outside of the path.
fn stroke_box(s: &StrokeLayer, line: &kurbo::BezPath, b: Rect, whole: Whole, number: usize) -> Rect {
    let mut plain = StrokeLayer { start_arrow: None, end_arrow: None, ..s.clone() };
    if s.align == StrokeAlign::Outside {
        (plain.width, plain.align) = (aligned_width(s, whole.closed), StrokeAlign::Center);
    }
    let mut painted = plain.bounds_on(line, b);
    for (head, end) in whole.heads.into_iter().zip([false, true]) {
        if head == Some(number) {
            let reach = s.head_reach(end);
            painted = painted.union(b.inflate(reach, reach));
        }
    }
    painted.inflate(s.paint.contour_outset(), s.paint.contour_outset())
}

/// The path through `pts`, at least one of them. One point gives a subpath without length.
fn polyline(pts: &[kurbo::Point], closed: bool) -> kurbo::BezPath {
    let mut path = kurbo::BezPath::new();
    if let Some(first) = pts.first() {
        path.move_to(*first);
        if pts.len() == 1 {
            path.line_to(*first);
        }
        pts.iter().skip(1).for_each(|p| path.line_to(*p));
        if closed {
            path.close_path();
        }
    }
    path
}

/// The box around `pts`.
fn bounds(pts: &[kurbo::Point]) -> Option<Rect> {
    let first = pts.first()?;
    let start = Rect::new(first.x, first.y, first.x, first.y);
    Some(pts.iter().fold(start, |b, p| Rect::new(b.x0.min(p.x), b.y0.min(p.y), b.x1.max(p.x), b.y1.max(p.y))))
}

/// Each drawn subpath of `path`: its number, its points as straight segments within `tolerance`, and
/// whether it is closed. Skips subpaths of one anchor and removes consecutive duplicate points. The numbers
/// are those that arrowheads are placed by ([`is_numbered`]).
fn subpaths(path: &kurbo::BezPath, tolerance: f64) -> Vec<(usize, Vec<kurbo::Point>, bool)> {
    let mut all: Vec<(Vec<kurbo::Point>, bool)> = vec![];
    kurbo::flatten(path.path_elements(tolerance), tolerance, |el| match el {
        PathEl::MoveTo(p) => all.push((vec![p], false)),
        PathEl::LineTo(p) => {
            if let Some((pts, _)) = all.last_mut() {
                pts.push(p);
            }
        }
        PathEl::ClosePath => {
            if let Some((_, closed)) = all.last_mut() {
                *closed = true;
            }
        }
        _ => {}
    });
    let counted = all.into_iter().filter(|(pts, closed)| pts.len() > 1 || *closed).enumerate();
    let drawn = counted.filter(|(_, (pts, _))| pts.len() > 1);
    drawn
        .map(|(i, (mut pts, closed))| {
            pts.dedup();
            (i, pts, closed)
        })
        .collect()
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
