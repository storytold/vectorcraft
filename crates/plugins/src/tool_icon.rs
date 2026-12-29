//! The icon a tool plug-in draws itself: its manifest's `iconSvg`, a small SVG document in the
//! interface ink and up to seven named colors.
//!
//! The document names a color and never gives its value. The app draws each named color in the
//! shade that reads on the interface brightness in use, so the colors a drawing may use are the
//! words of [`IconColor`] alone. [`ToolIcon::parse`] accepts shapes, paths and groups and refuses
//! every other element and attribute. It keeps the drawing as a flat list of checked paths, and
//! [`ToolIcon::to_svg`] writes a new document from them, so nothing else of the plug-in's text
//! reaches the code that draws icons. These limits are the host's own choice.

use std::str::FromStr;

use craft_geom::kurbo::{ParamCurveDeriv, PathSeg};
use craft_geom::{Affine, BezPath, ParamCurve, PathEl, Point, Rect, Shape, Vec2};
use craft_xml::{Doctype, El, Limits, Node, Options, UnknownEntity};
use svgtypes::{NumberListParser, SimplePathSegment, SimplifyingPathParser};

use crate::permissions::{MAX_SHOWN_FIELD, display_text};
use crate::{Error, Result};

/// Largest `iconSvg`, in bytes.
pub const MAX_BYTES: usize = 16 * 1024;

/// Most elements in the document, the `svg` element included.
pub const MAX_ELEMENTS: usize = 64;

/// Deepest nesting: the `svg` element is at depth 1.
pub const MAX_DEPTH: usize = 8;

/// Most line and curve segments in the drawing.
pub const MAX_SEGMENTS: usize = 2_000;

/// Largest coordinate, length or transform value, in units of the view box.
const MAX_VALUE: f64 = 10_000.0;

/// Where along a segment, or between two heights of a drawing, [`Part::has_fill`] looks for its fill.
const ROW_PLACES: [f64; 3] = [0.5, 0.21, 0.83];

/// Most gaps between the heights of a drawing's points that [`Part::fills_a_row`] looks at.
const MAX_ROW_GAPS: usize = 128;

const SVG_NS: &str = "http://www.w3.org/2000/svg";

/// The elements a drawing may use.
const ELEMENTS: &str = "svg, g, path, rect, circle, ellipse, line, polyline and polygon";

/// A color a drawing may name besides the interface ink.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IconColor {
    Red,
    Orange,
    Yellow,
    Green,
    Teal,
    Blue,
    Purple,
}

impl IconColor {
    pub const ALL: [IconColor; 7] =
        [IconColor::Red, IconColor::Orange, IconColor::Yellow, IconColor::Green, IconColor::Teal, IconColor::Blue, IconColor::Purple];

    /// The word a drawing writes for it in `fill` and `stroke`.
    pub fn name(self) -> &'static str {
        match self {
            IconColor::Red => "red",
            IconColor::Orange => "orange",
            IconColor::Yellow => "yellow",
            IconColor::Green => "green",
            IconColor::Teal => "teal",
            IconColor::Blue => "blue",
            IconColor::Purple => "purple",
        }
    }
}

/// What fills or strokes a part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Paint {
    None,
    /// `currentColor`, and a fill the drawing leaves out: the ink of the app's own icons.
    Ink,
    Named(IconColor),
}

/// What a group hands down to the elements in it.
#[derive(Clone, Copy, Debug)]
struct Style {
    fill: Paint,
    stroke: Paint,
    width: f64,
    cap: &'static str,
    join: &'static str,
    miter: f64,
    fill_rule: &'static str,
    transform: Affine,
}

/// One shape of the drawing as a path, with everything that paints it.
#[derive(Clone, Debug)]
struct Part {
    path: BezPath,
    style: Style,
}

/// A checked drawing.
#[derive(Clone, Debug)]
pub struct ToolIcon {
    view: Rect,
    /// In paint order.
    parts: Vec<Part>,
}

fn refused(why: impl std::fmt::Display) -> Error {
    Error::Manifest(format!("`iconSvg`: {why}"))
}

fn shown(s: &str) -> String {
    display_text(s, MAX_SHOWN_FIELD)
}

impl ToolIcon {
    /// Reads and checks a manifest's `iconSvg`. The error names what the drawing may not hold.
    pub fn parse(svg: &str) -> Result<ToolIcon> {
        if svg.len() > MAX_BYTES {
            return Err(refused(format!("the drawing is {} bytes (limit {MAX_BYTES})", svg.len())));
        }
        let limits = Limits { max_input: MAX_BYTES, max_depth: MAX_DEPTH, max_elements: MAX_ELEMENTS, max_attrs: 32, ..Limits::DEFAULT };
        let options =
            Options { strict: true, unknown_entity: UnknownEntity::Error, doctype: Doctype::Reject, ..Options::default() }.with_limits(limits);
        let root = options.parse(svg.as_bytes()).map_err(refused)?;
        if root.name != "svg" {
            return Err(refused(format!("the document is `<{}>`, not `<svg>`", shown(&root.name))));
        }
        let view = view_box(&root)?;
        let mut style = Style {
            fill: Paint::Ink,
            stroke: Paint::None,
            width: 1.0,
            cap: "butt",
            join: "miter",
            miter: 4.0,
            fill_rule: "nonzero",
            transform: Affine::IDENTITY,
        };
        for (key, value) in &root.attrs {
            match key.as_str() {
                "xmlns" if value == SVG_NS => {}
                // The icon is drawn at the size of the button.
                "viewBox" | "width" | "height" => {}
                _ if style.read(key, value)? => {}
                _ => return Err(unknown_attribute(&root, key)),
            }
        }
        let mut icon = ToolIcon { view, parts: Vec::new() };
        let mut segments = 0;
        icon.read_children(&root, style, &mut segments)?;
        if !icon.parts.iter().any(|part| part.shows_in(view)) {
            return Err(refused("the drawing is empty: nothing is painted inside its `viewBox`"));
        }
        Ok(icon)
    }

    /// Adds what the children of `parent` draw. The reader bounds how deep this goes.
    fn read_children(&mut self, parent: &El, inherited: Style, segments: &mut usize) -> Result<()> {
        for node in &parent.children {
            let el = match node {
                Node::El(el) => el,
                Node::Text(text) if text.trim().is_empty() => continue,
                _ => return Err(refused(format!("`<{}>` holds text, and a drawing has none", shown(&parent.name)))),
            };
            let mut style = inherited;
            if el.name == "g" {
                for (key, value) in &el.attrs {
                    if !style.read(key, value)? {
                        return Err(unknown_attribute(el, key));
                    }
                }
                self.read_children(el, style, segments)?;
                continue;
            }
            let geometry: &[&str] = match el.name.as_str() {
                "path" => &["d"],
                "rect" => &["x", "y", "width", "height", "rx", "ry"],
                "circle" => &["cx", "cy", "r"],
                "ellipse" => &["cx", "cy", "rx", "ry"],
                "line" => &["x1", "y1", "x2", "y2"],
                "polyline" | "polygon" => &["points"],
                _ => return Err(refused(format!("`<{}>` is not allowed: use {ELEMENTS}", shown(&el.name)))),
            };
            for (key, value) in &el.attrs {
                if !geometry.contains(&key.as_str()) && !style.read(key, value)? {
                    return Err(unknown_attribute(el, key));
                }
            }
            if let Some(child) = el.children.iter().find(|n| !matches!(n, Node::Text(t) if t.trim().is_empty())) {
                let what = if let Node::El(child) = child { format!("`<{}>`", shown(&child.name)) } else { "text".into() };
                return Err(refused(format!("`<{}>` holds {what}, and a shape holds nothing", el.name)));
            }
            let path = outline(el)?;
            if path.elements().is_empty() {
                continue;
            }
            *segments += path.segments().count();
            if *segments > MAX_SEGMENTS {
                return Err(refused(format!("the drawing has more than {MAX_SEGMENTS} line and curve segments")));
            }
            let bounds = path.control_box();
            if ![bounds.x0, bounds.y0, bounds.x1, bounds.y1].iter().all(|v| v.is_finite() && v.abs() <= MAX_VALUE) {
                return Err(refused(format!("`<{}>` reaches farther than {MAX_VALUE} units", el.name)));
            }
            self.parts.push(Part { path, style });
        }
        Ok(())
    }

    /// The drawing as a document of its own, with every named color written as `shade` gives it
    /// (`0xRRGGBB`). Each fill and each stroke is one `path` under the root, in paint order. The
    /// ones in a named color have the class `fixed`, and the ones in the interface ink have none.
    pub fn to_svg(&self, shade: impl Fn(IconColor) -> u32) -> String {
        let view = self.view;
        let mut out = format!(r#"<svg xmlns="{SVG_NS}" viewBox="{} {} {side} {side}">"#, view.x0, view.y0, side = view.width());
        for Part { path, style } in &self.parts {
            let shape = {
                let [a, b, c, d, e, f] = style.transform.as_coeffs();
                format!(r#" d="{}" transform="matrix({a} {b} {c} {d} {e} {f})""#, path.to_svg())
            };
            let color = |paint: Paint| match paint {
                Paint::None => None,
                Paint::Ink => Some(("", 0)),
                Paint::Named(named) => Some((r#" class="fixed""#, shade(named) & 0xff_ffff)),
            };
            if let Some((class, rgb)) = color(style.fill) {
                out += &format!(r##"<path{class}{shape} fill="#{rgb:06x}" fill-rule="{}"/>"##, style.fill_rule);
            }
            if let Some((class, rgb)) = color(style.stroke).filter(|_| style.width > 0.0) {
                let Style { width, cap, join, miter, .. } = style;
                out += &format!(
                    r##"<path{class}{shape} fill="none" stroke="#{rgb:06x}" stroke-width="{width}" stroke-linecap="{cap}" stroke-linejoin="{join}" stroke-miterlimit="{miter}"/>"##
                );
            }
        }
        out + "</svg>"
    }
}

impl Part {
    fn has_fill(&self) -> bool {
        // A fill closes each open subpath before counting winding.
        let mut closed = BezPath::new();
        for subpath in self.path.subpaths() {
            closed.extend(subpath.iter().copied());
            if subpath.last() != Some(&PathEl::ClosePath) {
                closed.close_path();
            }
        }
        // Whether the fill is on either side of `segment` at `t`.
        let filled_beside = |segment: PathSeg, t: f64| {
            let curve = segment.to_cubic();
            let derivative = curve.deriv();
            let mut tangent = derivative.eval(t).to_vec2();
            // Use the first nonzero derivative to find the direction at a stationary point.
            if tangent == Vec2::ZERO {
                tangent = derivative.deriv().eval(t).to_vec2();
                if tangent == Vec2::ZERO {
                    tangent = curve.p3 - curve.p0;
                }
            }
            if tangent == Vec2::ZERO {
                return false;
            }
            let on = segment.eval(t);
            let offset = Vec2::new(-tangent.y, tangent.x) * (1e-6 / tangent.hypot().max(1.0));
            [on + offset, on - offset].into_iter().any(|point| {
                let winding = closed.winding(point);
                if self.style.fill_rule == "evenodd" { winding % 2 != 0 } else { winding != 0 }
            })
        };
        // The midpoints find the fill of most drawings. Where segments cross at their midpoints, both sides
        // can be outside the fill, so uneven places on each segment follow. Segments can cross at all of
        // these, and rows across the drawing then tell.
        ROW_PLACES.into_iter().any(|t| closed.segments().any(|segment| filled_beside(segment, t))) || self.fills_a_row(&closed)
    }

    /// Whether the fill of `closed`, this path with each subpath closed, is wider than a point on a
    /// horizontal row between the heights of its points. At most about [`MAX_ROW_GAPS`] of the gaps
    /// between those heights are looked at, spread over the drawing.
    fn fills_a_row(&self, closed: &BezPath) -> bool {
        let bounds = closed.bounding_box();
        let size = bounds.width().max(bounds.height());
        if size <= 0.0 {
            return false;
        }
        let mut edges: Vec<(Point, Point)> = vec![];
        let (mut first, mut last) = (Point::ZERO, Point::ZERO);
        craft_geom::flatten(closed.iter(), (size * 1e-3).min(0.05), |el| match el {
            PathEl::MoveTo(p) => (first, last) = (p, p),
            PathEl::LineTo(p) => {
                edges.push((last, p));
                last = p;
            }
            PathEl::ClosePath => {
                edges.push((last, first));
                last = first;
            }
            PathEl::QuadTo(..) | PathEl::CurveTo(..) => {}
        });
        let mut heights: Vec<f64> = edges.iter().map(|(from, _)| from.y).collect();
        heights.sort_by(f64::total_cmp);
        heights.dedup();
        let filled_at = |y: f64| {
            // Where the edges cross the row, and which way: from left to right they add up to the winding.
            let crossing = |(a, b): &(Point, Point)| {
                let turn = if a.y <= y { 1 } else { -1 };
                ((a.y <= y) != (b.y <= y)).then_some((a.x + (b.x - a.x) * (y - a.y) / (b.y - a.y), turn))
            };
            let mut crossings: Vec<(f64, i32)> = edges.iter().filter_map(crossing).collect();
            crossings.sort_by(|a, b| a.0.total_cmp(&b.0));
            let inside = |winding: i32| if self.style.fill_rule == "evenodd" { winding % 2 != 0 } else { winding != 0 };
            let mut winding = 0;
            let mut widest = (0.0, 0.0);
            for ((from, turn), (to, _)) in crossings.iter().zip(crossings.iter().skip(1)) {
                winding += turn;
                if inside(winding) && to - from > widest.1 - widest.0 {
                    widest = (*from, *to);
                }
            }
            // Lines in place of a curve can leave a gap that the curve itself doesn't.
            widest.1 - widest.0 > 1e-6 && inside(closed.winding(Point::new((widest.0 + widest.1) / 2.0, y)))
        };
        let step = heights.len().div_ceil(MAX_ROW_GAPS).max(1);
        let mut gaps = heights.iter().zip(heights.iter().skip(1)).step_by(step);
        gaps.any(|(top, bottom)| ROW_PLACES.into_iter().any(|t| filled_at(top + (bottom - top) * t)))
    }

    /// Whether it paints an area inside `view`, as far as its bounds tell.
    fn shows_in(&self, view: Rect) -> bool {
        // A path of one point has no segment to fill or stroke.
        if self.path.elements().len() < 2 {
            return false;
        }
        let bounds = self.path.bounding_box();
        let meets = |r: Rect| {
            let seen = self.style.transform.transform_rect_bbox(r).intersect(view);
            seen.width() > 0.0 && seen.height() > 0.0
        };
        let half = self.style.width / 2.0;
        let join = if self.style.join == "miter" { self.style.miter } else { 1.0 };
        let cap = if self.style.cap == "square" { std::f64::consts::SQRT_2 } else { 1.0 };
        let padding = half * join.max(cap);
        (self.style.fill != Paint::None && meets(bounds) && self.has_fill())
            || (self.style.stroke != Paint::None && half > 0.0 && meets(bounds.inflate(padding, padding)))
    }
}

impl Style {
    /// Reads `key` when it is an attribute every element may have; false when it isn't one.
    fn read(&mut self, key: &str, value: &str) -> Result<bool> {
        let one_of = |list: &[&'static str]| {
            let found = list.iter().copied().find(|v| *v == value.trim());
            found.ok_or_else(|| refused(format!("`{key}` is `{}`: use {}", shown(value), list.join(", "))))
        };
        match key {
            "fill" => self.fill = paint(key, value)?,
            "stroke" => self.stroke = paint(key, value)?,
            "stroke-width" => self.width = length(key, value)?,
            "stroke-linecap" => self.cap = one_of(&["butt", "round", "square"])?,
            "stroke-linejoin" => self.join = one_of(&["miter", "round", "bevel"])?,
            "stroke-miterlimit" => {
                self.miter = number(key, value)?;
                if self.miter < 1.0 {
                    return Err(refused("`stroke-miterlimit` is at least 1"));
                }
            }
            "fill-rule" => self.fill_rule = one_of(&["nonzero", "evenodd"])?,
            "transform" => {
                let t = svgtypes::Transform::from_str(value).map_err(|_| refused(format!("`transform` can't be read: `{}`", shown(value))))?;
                let all = self.transform * Affine::new([t.a, t.b, t.c, t.d, t.e, t.f]);
                if !all.as_coeffs().iter().all(|v| v.is_finite() && v.abs() <= MAX_VALUE) {
                    return Err(refused(format!("`transform` goes beyond {MAX_VALUE}")));
                }
                self.transform = all;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}

fn unknown_attribute(el: &El, key: &str) -> Error {
    refused(format!("`{}` on `<{}>` is not allowed", shown(key), shown(&el.name)))
}

fn paint(key: &str, value: &str) -> Result<Paint> {
    match value.trim() {
        "none" => Ok(Paint::None),
        "currentColor" => Ok(Paint::Ink),
        name => match IconColor::ALL.into_iter().find(|c| c.name() == name) {
            Some(color) => Ok(Paint::Named(color)),
            None => {
                let names = IconColor::ALL.map(IconColor::name).join(", ");
                Err(refused(format!("`{key}` is `{}`: use none, currentColor (the interface ink), {names}", shown(name))))
            }
        },
    }
}

fn number(key: &str, value: &str) -> Result<f64> {
    checked_number(key, value, value.trim().parse().ok())
}

fn checked_number(key: &str, value: &str, parsed: Option<f64>) -> Result<f64> {
    parsed
        .filter(|v| v.is_finite() && v.abs() <= MAX_VALUE)
        .ok_or_else(|| refused(format!("`{key}` is `{}`: give a number up to {MAX_VALUE}, without a unit", shown(value))))
}

/// A number that isn't negative.
fn length(key: &str, value: &str) -> Result<f64> {
    let v = number(key, value)?;
    if v < 0.0 { Err(refused(format!("`{key}` is negative"))) } else { Ok(v) }
}

fn numbers(key: &str, value: &str) -> Result<Vec<f64>> {
    NumberListParser::from(value.trim()).map(|parsed| checked_number(key, value, parsed.ok())).collect()
}

fn view_box(root: &El) -> Result<Rect> {
    let Some(value) = root.attr("viewBox") else {
        return Err(refused("`<svg>` needs a `viewBox`, such as `0 0 24 24`"));
    };
    match numbers("viewBox", value)?[..] {
        [x, y, w, h] if w >= 1.0 && w == h => Ok(Rect::new(x, y, x + w, y + h)),
        _ => Err(refused(format!("`viewBox` is `{}`: give a square of at least 1 unit, such as `0 0 24 24`", shown(value)))),
    }
}

/// The path that `el`, a shape, draws. An element without an area or a length gives an empty one.
fn outline(el: &El) -> Result<BezPath> {
    let coordinate = |key: &str| el.attr(key).map_or(Ok(0.0), |v| number(key, v));
    let side = |key: &str| el.attr(key).map(|v| length(key, v)).transpose();
    let ellipse = |cx: f64, cy: f64, rx: f64, ry: f64| {
        if rx == 0.0 || ry == 0.0 {
            return String::new();
        }
        format!("M{} {cy}A{rx} {ry} 0 0 1 {} {cy}A{rx} {ry} 0 0 1 {} {cy}Z", cx - rx, cx + rx, cx - rx)
    };
    let data = match el.name.as_str() {
        "path" => el.attr("d").unwrap_or_default().to_string(),
        "circle" => {
            let r = side("r")?.unwrap_or(0.0);
            ellipse(coordinate("cx")?, coordinate("cy")?, r, r)
        }
        "ellipse" => {
            let (rx, ry) = (side("rx")?, side("ry")?);
            // A radius left out is as long as the other one.
            ellipse(coordinate("cx")?, coordinate("cy")?, rx.or(ry).unwrap_or(0.0), ry.or(rx).unwrap_or(0.0))
        }
        "rect" => {
            let (x, y) = (coordinate("x")?, coordinate("y")?);
            let (w, h) = (side("width")?.unwrap_or(0.0), side("height")?.unwrap_or(0.0));
            let (rx, ry) = (side("rx")?, side("ry")?);
            let (rx, ry) = (rx.or(ry).unwrap_or(0.0).min(w / 2.0), ry.or(rx).unwrap_or(0.0).min(h / 2.0));
            let (right, bottom) = (x + w, y + h);
            if w == 0.0 || h == 0.0 {
                String::new()
            } else if rx == 0.0 || ry == 0.0 {
                format!("M{x} {y}H{right}V{bottom}H{x}Z")
            } else {
                let arc = format!("A{rx} {ry} 0 0 1");
                format!(
                    "M{} {y}H{}{arc} {right} {}V{}{arc} {} {bottom}H{}{arc} {x} {}V{}{arc} {} {y}Z",
                    x + rx,
                    right - rx,
                    y + ry,
                    bottom - ry,
                    right - rx,
                    x + rx,
                    bottom - ry,
                    y + ry,
                    x + rx
                )
            }
        }
        "line" => format!("M{} {}L{} {}", coordinate("x1")?, coordinate("y1")?, coordinate("x2")?, coordinate("y2")?),
        _ => {
            let points = numbers("points", el.attr("points").unwrap_or_default())?;
            if points.len() % 2 != 0 {
                return Err(refused("`points` has an odd number of coordinates"));
            }
            let mut d: String =
                points.as_chunks::<2>().0.iter().enumerate().map(|(i, p)| format!("{}{} {}", if i == 0 { "M" } else { "L" }, p[0], p[1])).collect();
            if el.name == "polygon" && !d.is_empty() {
                d.push('Z');
            }
            d
        }
    };
    let mut path = BezPath::new();
    for segment in SimplifyingPathParser::from(data.as_str()) {
        match segment.map_err(|e| refused(format!("the path data of `<{}>` can't be read: {e}", el.name)))? {
            SimplePathSegment::MoveTo { x, y } => path.move_to((x, y)),
            SimplePathSegment::LineTo { x, y } => path.line_to((x, y)),
            SimplePathSegment::Quadratic { x1, y1, x, y } => path.quad_to((x1, y1), (x, y)),
            SimplePathSegment::CurveTo { x1, y1, x2, y2, x, y } => path.curve_to((x1, y1), (x2, y2), (x, y)),
            SimplePathSegment::ClosePath => path.close_path(),
        }
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn svg(body: &str) -> String {
        format!(r#"<svg xmlns="{SVG_NS}" viewBox="0 0 24 24">{body}</svg>"#)
    }

    fn drawn(body: &str) -> String {
        ToolIcon::parse(&svg(body)).unwrap().to_svg(|c| 0x10_0000 + IconColor::ALL.iter().position(|k| *k == c).unwrap() as u32)
    }

    fn why(document: &str) -> String {
        ToolIcon::parse(document).map(|_| ()).unwrap_err().to_string()
    }

    /// A shape with a fill in one color and a stroke in another becomes two parts, fill first, and
    /// each named color takes the shade the caller gives.
    #[test]
    fn a_named_color_is_drawn_in_the_shade_the_app_gives() {
        for (i, color) in IconColor::ALL.into_iter().enumerate() {
            let out = drawn(&format!(r#"<rect x="2" y="2" width="20" height="20" fill="{}" stroke="currentColor"/>"#, color.name()));
            let (fill, stroke) = out.split_once("/>").unwrap();
            assert!(fill.contains(r#"class="fixed""#) && fill.contains(&format!("fill=\"#{:06x}\"", 0x10_0000 + i)), "{out}");
            assert!(!stroke.contains("class") && stroke.contains(r##"fill="none" stroke="#000000""##), "{out}");
        }
    }

    /// Groups hand their paint and transforms down, and an element's own values win.
    #[test]
    fn groups_pass_paint_and_transforms_down() {
        let out = drawn(
            r#"<g fill="none" stroke="red" transform="translate(4 0)"><g transform="scale(2)"><line x1="0" y1="1" x2="4" y2="1"/></g><line x1="0" y1="9" x2="4" y2="9" stroke="blue"/></g>"#,
        );
        let parts: Vec<&str> = out.split("<path").skip(1).collect();
        assert_eq!(parts.len(), 2, "{out}");
        assert!(parts[0].contains("matrix(2 0 0 2 4 0)") && parts[0].contains("#100000"), "{out}");
        assert!(parts[1].contains("matrix(1 0 0 1 4 0)") && parts[1].contains("#100005"), "{out}");
    }

    /// Every shape gets the outline its attributes describe.
    #[test]
    fn each_shape_becomes_the_path_it_describes() {
        for (body, bounds) in [
            (r#"<circle cx="12" cy="10" r="5"/>"#, Rect::new(7.0, 5.0, 17.0, 15.0)),
            (r#"<ellipse cx="12" cy="12" rx="6" ry="2"/>"#, Rect::new(6.0, 10.0, 18.0, 14.0)),
            (r#"<rect x="3" y="4" width="10" height="8" rx="2"/>"#, Rect::new(3.0, 4.0, 13.0, 12.0)),
            (r#"<polygon points="2,3 20,3 11 21"/>"#, Rect::new(2.0, 3.0, 20.0, 21.0)),
            (r#"<polygon points="2-2 22,12 2,22"/>"#, Rect::new(2.0, -2.0, 22.0, 22.0)),
            (r#"<path d="M1 2h9v7h-9z"/>"#, Rect::new(1.0, 2.0, 10.0, 9.0)),
            // A smooth curve after a line starts straight: its first control point is where the line ends.
            (r#"<path d="M2 2L12 12S12 12 12 20Z"/>"#, Rect::new(2.0, 2.0, 12.0, 20.0)),
        ] {
            let icon = ToolIcon::parse(&svg(body)).unwrap();
            let got = icon.parts[0].path.bounding_box();
            let off = [got.x0 - bounds.x0, got.y0 - bounds.y0, got.x1 - bounds.x1, got.y1 - bounds.y1];
            assert!(off.iter().all(|d| d.abs() < 0.01), "{body}: {got:?}");
        }
        let round = ToolIcon::parse(&svg(r#"<rect x="0" y="0" width="10" height="10" rx="5"/>"#)).unwrap();
        let area = round.parts[0].path.area().abs();
        assert!((area - std::f64::consts::PI * 25.0).abs() < 0.1, "a rectangle rounded to a circle: {area}");
    }

    #[test]
    fn what_a_drawing_may_not_hold_is_refused_and_named() {
        let ok = r#"<rect width="9" height="9"/>"#;
        for (body, says) in [
            ("<script>1</script>".to_string(), "`<script>` is not allowed"),
            (r#"<a href="https://example.org"><rect width="9" height="9"/></a>"#.into(), "`<a>`"),
            (r#"<image href="a.png" width="9" height="9"/>"#.into(), "`<image>`"),
            ("<text>Hi</text>".into(), "`<text>`"),
            ("<style>rect{fill:pink}</style>".into(), "`<style>`"),
            (r#"<filter id="f"/>"#.into(), "`<filter>`"),
            (r##"<use href="#a"/>"##.into(), "`<use>`"),
            (r#"<rect width="9" height="9" style="fill:pink"/>"#.into(), "`style` on `<rect>`"),
            (r#"<rect width="9" height="9" onclick="x()"/>"#.into(), "`onclick`"),
            (r#"<rect width="9" height="9" class="fixed"/>"#.into(), "`class`"),
            (r#"<rect width="9" height="9" opacity="0.5"/>"#.into(), "`opacity`"),
            (r#"<rect width="9" height="9"><title>a</title></rect>"#.into(), "holds `<title>`"),
            (r##"<rect width="9" height="9" fill="#ff0000"/>"##.into(), "`fill` is `#ff0000`"),
            (r#"<rect width="9" height="9" fill="pink"/>"#.into(), "red, orange, yellow, green, teal, blue, purple"),
            (r#"<rect width="9" height="9" stroke="url(#g)"/>"#.into(), "`stroke` is"),
            (r#"<rect width="9px" height="9"/>"#.into(), "without a unit"),
            (r#"<rect width="NaN" height="9"/>"#.into(), "`width` is `NaN`"),
            (r#"<rect width="-1" height="9"/>"#.into(), "`width` is negative"),
            (r#"<rect width="9" height="9" transform="spin(3)"/>"#.into(), "`transform` can't be read"),
            (r#"<path d="M0 0 q nonsense"/>"#.into(), "path data of `<path>`"),
            (r#"<path d="M2 2H20V20H2Z !"/>"#.into(), "path data of `<path>`"),
            (r#"<path d="M0 0 h9000 h9000 v5 z"/>"#.into(), "reaches farther than"),
            (r#"<polyline points="1 2 3" stroke="red"/>"#.into(), "odd number"),
            (format!("{ok}loose text"), "holds text"),
            (format!("{ok}&secret;"), "not defined"),
        ] {
            assert!(why(&svg(&body)).contains(says), "{body}: {}", why(&svg(&body)));
        }
        assert!(why(&format!("<!DOCTYPE svg>{}", svg(ok))).contains("document type"));
        assert!(why("<html/>").contains("not `<svg>`") && why("no markup").contains("iconSvg"));
        for (view, says) in [("", "needs a `viewBox`"), (r#"viewBox="0 0 24 16""#, "square"), (r#"viewBox="0 0 0 0""#, "square")] {
            assert!(why(&format!("<svg {view}>{ok}</svg>")).contains(says), "{view}");
        }
    }

    #[test]
    fn a_drawing_that_paints_nothing_is_refused() {
        for body in [
            "",
            r#"<rect width="0" height="9"/>"#,
            r#"<rect width="9" height="9" fill="none"/>"#,
            r#"<rect x="30" y="0" width="9" height="9"/>"#,
            r#"<path d="M3 3" stroke="red"/>"#,
            r#"<line x1="1" y1="5" x2="20" y2="5"/>"#,
            r#"<path d="M2 2L20 20L9 9Z"/>"#,
            r#"<path d="M2 2L20 2M2 9L9 20"/>"#,
            r#"<path d="M2 2H20V20H2ZM2 2H20V20H2Z" fill-rule="evenodd"/>"#,
            r#"<path d="M2 2H20V20H2ZM2 2V20H20V2Z" fill-rule="nonzero"/>"#,
            r#"<line x1="1" y1="5" x2="20" y2="5" stroke="red" stroke-width="0"/>"#,
            // A shallow curve and back along its two halves, which lines can stand in for differently.
            r#"<path d="M2 2Q12 2.02 22 2Q17 2.01 12 2.01Q7 2.01 2 2Z"/>"#,
        ] {
            assert!(why(&svg(body)).contains("empty"), "{body}: {}", why(&svg(body)));
        }
        assert!(ToolIcon::parse(&svg(r#"<line x1="1" y1="5" x2="20" y2="5" stroke="red"/>"#)).is_ok());
        assert!(ToolIcon::parse(&svg(r#"<path d="M30 10L25.5 12L30 14" fill="none" stroke="red" stroke-width="2"/>"#)).is_ok());
        // The curve and the line that closes it cross at the midpoint of both, between two filled lobes.
        assert!(ToolIcon::parse(&svg(r#"<path d="M2 12C8 2 16 22 22 12Z"/>"#)).is_ok());
        // Long, narrow spikes whose sides are outside the fill at each place looked at on them.
        let spikes = r#"<path d="M2 2L2002 2L22 2L-978 2002L12 22L-988 -1978L2 2Z"/>"#;
        assert_eq!(ToolIcon::parse(&svg(spikes)).err().map(|e| e.to_string()), None);
    }

    /// Each limit refuses one more than it allows and takes exactly as much.
    #[test]
    fn the_size_of_a_drawing_is_bounded() {
        let dot = r#"<rect width="9" height="9"/>"#;
        assert!(ToolIcon::parse(&svg(&dot.repeat(MAX_ELEMENTS - 1))).is_ok());
        assert!(why(&svg(&dot.repeat(MAX_ELEMENTS))).contains("elements"));
        let nested = |groups: usize| svg(&format!("{}{dot}{}", "<g>".repeat(groups), "</g>".repeat(groups)));
        assert!(ToolIcon::parse(&nested(MAX_DEPTH - 2)).is_ok());
        assert!(why(&nested(MAX_DEPTH - 1)).contains("nested deeper"));
        let zigzag = |extra: &str| {
            // The first line and the closing line count, and the move does not.
            svg(&format!(r#"<path d="M0 0h1{}{extra}Z" fill="none" stroke="red"/>"#, "h9v9".repeat((MAX_SEGMENTS - 2) / 2)))
        };
        assert!(ToolIcon::parse(&zigzag("")).is_ok());
        let over = zigzag("h1");
        assert!(over.len() <= MAX_BYTES);
        assert!(why(&over).contains(&format!("more than {MAX_SEGMENTS} line and curve segments")));
        assert!(why(&svg(&" ".repeat(MAX_BYTES))).contains("bytes (limit"));
    }
}
