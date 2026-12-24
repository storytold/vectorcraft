//! The `graphics` object of ScriptUI's windows and controls, as the help page
//! <https://extendscript.docsforadobe.dev/user-interface-tools/graphic-customization-objects/> and
//! the JavaScript Tools Guide's "Graphic customization objects"
//! (<https://raw.githubusercontent.com/Adobe-CEP/CEP-Resources/master/ExtendScript-Toolkit/Guides/JavaScript%20Tools%20Guide%20CC.pdf#page=156>)
//! describe it, and the `ScriptUI.newFont` the help page
//! <https://extendscript.docsforadobe.dev/user-interface-tools/scriptui-class/> describes.
//!
//! Every window and control has a `graphics` object, made the first time a script reads it. Its
//! `newBrush(type, color)` and `newPen(type, color[, lineWidth])` make brushes and pens: `type` is
//! `BrushType.SOLID_COLOR` or `THEME_COLOR` (`PenType` for a pen; both are also on the global
//! `ScriptUIGraphics`), and `color` is an array of three or four numbers from 0 to 1 (red, green,
//! blue and an optional opacity) for a solid color, or a theme's name. A theme brush paints with
//! the dialog's own background color and a theme pen with its own text color, whatever the name;
//! those are VectorCraft's own colors. A pen's `lineWidth` is 1 when it is omitted. A type that is
//! neither constant, a color array of another length or with a number outside 0 to 1, an empty
//! theme name and a width that is negative or not finite throw. `backgroundColor` and
//! `disabledBackgroundColor` take a brush and `foregroundColor` and `disabledForegroundColor` a pen,
//! or `null` for the dialog's own colors; `font` takes a font from `ScriptUI.newFont(name[, style,
//! size])`, whose style is one of `ScriptUI.FontStyle`'s names (REGULAR when omitted) and whose
//! size is from above 0 to [`MAX_FONT_SIZE`] (12 when omitted). Any other value throws a
//! `TypeError`.
//!
//! `newPath()`, `moveto(x, y)`, `lineto(x, y)`, `rectPath(left, top[, width, height])`,
//! `ellipsePath(left, top[, width, height])` and `closePath()` build the current path
//! (`currentPath`, with its `currentPoint`), in pixels from the control's top left corner. A
//! rectangle or ellipse without a width or height reaches to the control's right or bottom edge.
//! `lineto` with no current point throws, as do a coordinate that is not finite and a negative width
//! or height. A path holds at most [`MAX_PATH_POINTS`] points: a move or a line counts one, a
//! rectangle four and an ellipse [`ELLIPSE_POINTS`]. A `closePath()` right after another one adds
//! nothing.
//!
//! A window's or control's `onDraw` runs, with a draw state whose keys, buttons, focus and pointer
//! are all false, each time the dialog is described for the host: when `show()` opens it and each
//! time it waits again. In it, `fillPath(brush[, path])`, `strokePath(pen[, path])`,
//! `drawString(text, pen, x, y[, font])` and `drawOSControl()` draw on that control; outside its own
//! `onDraw` they throw. A filled path is filled by the nonzero rule, each of its figures closed. An
//! empty string or path draws nothing. The drawing goes in the description in the order it was
//! made, with the place `drawOSControl()` was called: what came before is drawn under the
//! control's own look and the rest over it. A window or control whose `onDraw` does not call it
//! shows only its drawing; a button, check box or radio button still takes clicks and the keyboard,
//! and an edit field, a list and a slider always show their own control. An `onDraw` that throws
//! leaves its control with its own look and the dialog as it was, and the description gives its
//! error. A description holds at most [`MAX_DRAW_OPS`] drawing operations and [`MAX_DRAW_POINTS`]
//! path points in all; more throw a `RangeError` in the `onDraw` that drew them.
//!
//! `measureString(text[, font, boundingWidth])` gives the width and height of `text` by
//! VectorCraft's own estimate: a character [`CHAR`] pixels wide and a line [`LINE`] pixels high at
//! 12 points, in proportion at other sizes, with lines wrapped at `boundingWidth`.
//! `drawFocusRing` and `drawImage` throw an `Error` that says they are not available yet.
//!
//! The limits and estimates here are VectorCraft's own.

use std::collections::{HashMap, HashSet};

use super::{
    MAX_CONTROLS, MAX_DEPTH, MAX_TEXT_BYTES, PARENT, element, error, kids_of, kind_of, list, number_arg, object_slot, range, set_open, set_slot, slot,
};
use crate::builtins::{accessor_native, arg, data, method, native};
use crate::heap::{Class, ENUMERABLE, NativeFn, NativeKind, OBJECT_BYTES, ObjId, Object, PATH_PART_BYTES, PROP_BYTES, Prop, key};
use crate::host::Data;
use crate::interp::{Abrupt, Interp, JsResult};
use crate::value::{Value, index_key};

/// The most drawing operations one description holds.
pub const MAX_DRAW_OPS: usize = 4096;
/// The most points one path holds.
pub const MAX_PATH_POINTS: usize = 1024;
/// The most path points the drawing operations of one description hold in all.
pub const MAX_DRAW_POINTS: usize = 65536;
/// The points an ellipse counts as in a path, and the points it is drawn with.
pub const ELLIPSE_POINTS: usize = 32;
/// The largest font size, in points.
pub const MAX_FONT_SIZE: f64 = 1024.0;
/// The size of a font made without one, and of a control's font until a script sets one.
pub const DEFAULT_FONT_SIZE: f64 = 12.0;
/// A character's width and a line's height at [`DEFAULT_FONT_SIZE`], in pixels.
pub const CHAR: f64 = 7.0;
pub const LINE: f64 = 16.0;
/// The longest theme name.
const MAX_THEME_BYTES: usize = 256;
/// The longest error message a description gives for an `onDraw` that threw.
const MAX_ERROR_BYTES: usize = 1024;

/// The values of `BrushType` and `PenType`.
const SOLID_COLOR: f64 = 0.0;
const THEME_COLOR: f64 = 1.0;
/// `ScriptUI.FontStyle`'s names.
const FONT_STYLES: [&str; 4] = ["REGULAR", "BOLD", "ITALIC", "BOLDITALIC"];
/// The name of a control's font until a script sets one.
const DEFAULT_FONT: &str = "dialog";

/// An element's `graphics` object.
const GRAPHICS: &str = "__vcGraphics";
/// The element a `graphics` object belongs to.
const OWNER: &str = "__vcOwner";
const BACKGROUND: &str = "__vcBackground";
const FOREGROUND: &str = "__vcForeground";
const DISABLED_BACKGROUND: &str = "__vcDisabledBackground";
const DISABLED_FOREGROUND: &str = "__vcDisabledForeground";
const FONT: &str = "__vcFont";
const PATH: &str = "__vcPath";
const POINT: &str = "__vcPoint";
/// The point the current figure started at, which `closePath` goes back to.
const START: &str = "__vcStart";
/// What a brush, pen or font object is: `brush`, `pen` or `font`.
const PAINT: &str = "__vcPaint";
const COLOR: &str = "__vcColor";
const THEME: &str = "__vcTheme";
const WIDTH: &str = "__vcWidth";
const NAME: &str = "__vcName";
const STYLE: &str = "__vcStyle";
const SIZE: &str = "__vcSize";

/// One part of a path: a move, a line, a rectangle or an ellipse (left, top, width and height,
/// `NaN` for a side that reaches to the control's edge), or a close.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum PathPart {
    Move(f64, f64),
    Line(f64, f64),
    Rect([f64; 4]),
    Ellipse([f64; 4]),
    Close,
}

impl PathPart {
    /// The points the part counts as.
    fn points(&self) -> usize {
        match self {
            PathPart::Move(..) | PathPart::Line(..) => 1,
            PathPart::Rect(_) => 4,
            PathPart::Ellipse(_) => ELLIPSE_POINTS,
            PathPart::Close => 0,
        }
    }

    fn data(&self) -> Data {
        let n = |v: f64| if v.is_nan() { Data::Null } else { Data::Number(v) };
        let named = |name: &str, values: &[f64]| {
            let mut a = vec![Data::String(name.into())];
            a.extend(values.iter().map(|v| n(*v)));
            Data::Array(a)
        };
        match self {
            PathPart::Move(x, y) => named("moveto", &[*x, *y]),
            PathPart::Line(x, y) => named("lineto", &[*x, *y]),
            PathPart::Rect(r) => named("rect", r),
            PathPart::Ellipse(r) => named("ellipse", r),
            PathPart::Close => named("close", &[]),
        }
    }
}

/// The drawing of the element whose `onDraw` runs.
#[derive(Clone, Debug)]
pub(crate) struct Recording {
    pub(crate) element: ObjId,
    ops: Vec<Data>,
    control_at: Option<usize>,
}

/// What an element's `onDraw` drew, and the error it threw.
pub(crate) struct Drawn {
    ops: Vec<Data>,
    control_at: Option<usize>,
    pub(crate) error: Option<String>,
}

/// The objects [`install`] makes: the prototype of `graphics` objects and the `graphics` getter.
pub(crate) struct Installed {
    pub(crate) proto: ObjId,
    pub(crate) getter: ObjId,
}

fn type_name(paint: &str) -> &'static str {
    match paint {
        "brush" => "a brush made with newBrush",
        "pen" => "a pen made with newPen",
        _ => "a font made with ScriptUI.newFont",
    }
}

/// `v` as a brush, pen or font object of kind `paint`.
fn paint_of(i: &Interp, v: &Value, paint: &str) -> JsResult<Option<ObjId>> {
    let Some(o) = v.as_object() else { return Ok(None) };
    Ok(match slot(i, o, PAINT)? {
        Value::String(s) if s.to_rust_string() == paint => Some(o),
        _ => None,
    })
}

/// `v` as a brush, pen or font object of kind `paint`, or a `TypeError` naming `what`.
fn paint_arg(i: &mut Interp, v: &Value, paint: &str, what: &str) -> JsResult<ObjId> {
    match paint_of(i, v, paint)? {
        Some(o) => Ok(o),
        None => Err(i.type_error(&format!("{what}: give {}", type_name(paint)))),
    }
}

/// `this` as a `graphics` object, and the element it belongs to.
fn graphics_this(i: &mut Interp, this: &Value, what: &str) -> JsResult<(ObjId, ObjId)> {
    if let Some(g) = this.as_object()
        && let Some(owner) = object_slot(i, g, OWNER)?
        && kind_of(i, &Value::Object(owner))?.is_some()
    {
        return Ok((g, owner));
    }
    Err(i.type_error(&format!("{what}: this is not a ScriptUI graphics object")))
}

/// A new ordinary object with room for `props` properties.
fn new_plain(i: &mut Interp, props: usize) -> JsResult<ObjId> {
    i.reserve_heap(OBJECT_BYTES.saturating_add(PROP_BYTES.saturating_mul(props)))?;
    Ok(i.new_object())
}

/// An array `[a, b]` with the properties `names` set to `a` and `b`: a point or a dimension.
fn pair(i: &mut Interp, a: f64, b: f64, names: [&str; 2]) -> JsResult<Value> {
    let o = list(i, &[Value::Number(a), Value::Number(b)], true)?;
    i.rooted(&[Value::Object(o)], |i| {
        set_open(i, o, names[0], Value::Number(a))?;
        set_open(i, o, names[1], Value::Number(b))?;
        Ok(Value::Object(o))
    })
}

fn point(i: &mut Interp, x: f64, y: f64) -> JsResult<Value> {
    pair(i, x, y, ["x", "y"])
}

/// The type of a brush or pen: `SOLID_COLOR` or `THEME_COLOR`.
fn paint_type(i: &mut Interp, v: &Value, what: &str) -> JsResult<f64> {
    match v {
        Value::Number(n) if *n == SOLID_COLOR || *n == THEME_COLOR => Ok(*n),
        _ => Err(error(i, &format!("{what}: the type must be SOLID_COLOR or THEME_COLOR"))),
    }
}

/// A solid color: three or four numbers from 0 to 1, the opacity 1 when there are three.
fn solid_color(i: &mut Interp, v: &Value, what: &str) -> JsResult<[f64; 4]> {
    let Some(o) = v.as_object().filter(|o| matches!(i.object(*o).map(|x| &x.class), Ok(Class::Array { .. }))) else {
        return Err(i.type_error(&format!("{what}: give the color as an array of three or four numbers")));
    };
    let length = match &i.object(o)?.class {
        Class::Array { length, .. } => *length,
        _ => 0,
    };
    if !(3..=4).contains(&length) {
        return Err(range(i, &format!("{what}: the color has {length} numbers; give three or four")));
    }
    let mut rgba = [1.0; 4];
    for (n, c) in rgba.iter_mut().enumerate().take(length as usize) {
        let part = i.get_value(v, &index_key(n as u32))?;
        *c = match part {
            Value::Number(x) if (0.0..=1.0).contains(&x) => x,
            Value::Number(_) => return Err(range(i, &format!("{what}: each number of the color must be from 0 to 1"))),
            _ => return Err(i.type_error(&format!("{what}: each part of the color must be a number"))),
        };
    }
    Ok(rgba)
}

fn theme_name(i: &mut Interp, v: &Value, what: &str) -> JsResult<String> {
    let name = match v {
        Value::String(s) => s.to_rust_string(),
        _ => return Err(i.type_error(&format!("{what}: give a theme color by its name"))),
    };
    if name.is_empty() || name.len() > MAX_THEME_BYTES {
        return Err(range(i, &format!("{what}: a theme name is 1 to {MAX_THEME_BYTES} bytes long")));
    }
    Ok(name)
}

/// A new brush or pen (`paint`) of `ty`, with its color or theme, and a pen's width.
fn new_paint(i: &mut Interp, paint: &str, ty: f64, color: &Value, width: Option<f64>, what: &str) -> JsResult<Value> {
    let (rgba, theme) = if ty == SOLID_COLOR { (Some(solid_color(i, color, what)?), None) } else { (None, Some(theme_name(i, color, what)?)) };
    let o = new_plain(i, 12)?;
    i.rooted(&[Value::Object(o)], |i| {
        set_slot(i, o, PAINT, Value::str(paint))?;
        set_open(i, o, "type", Value::Number(ty))?;
        match (rgba, theme) {
            (Some(rgba), _) => {
                let values = rgba.map(Value::Number);
                let kept = list(i, &values, false)?;
                set_slot(i, o, COLOR, Value::Object(kept))?;
                let shown = list(i, &values, true)?;
                set_open(i, o, "color", Value::Object(shown))?;
            }
            (None, Some(theme)) => {
                set_slot(i, o, THEME, Value::str(&theme))?;
                set_open(i, o, "theme", Value::str(&theme))?;
            }
            (None, None) => {}
        }
        if let Some(w) = width {
            set_slot(i, o, WIDTH, Value::Number(w))?;
            set_open(i, o, "lineWidth", Value::Number(w))?;
        }
        Ok(Value::Object(o))
    })
}

/// A brush's or pen's color as the description gives it.
fn paint_data(i: &Interp, o: ObjId) -> JsResult<Data> {
    let mut d = Vec::new();
    match (object_slot(i, o, COLOR)?, slot(i, o, THEME)?) {
        (Some(c), _) => {
            let number = |v: &Value| match v {
                Value::Number(n) => *n,
                _ => 1.0,
            };
            let values = super::list_values(i, c)?.iter().map(|v| Data::Number(number(v))).collect();
            d.push(("type".into(), Data::String("solid".into())));
            d.push(("color".into(), Data::Array(values)));
        }
        (None, Value::String(theme)) => {
            d.push(("type".into(), Data::String("theme".into())));
            d.push(("theme".into(), Data::String(theme.to_rust_string())));
        }
        _ => return Ok(Data::Null),
    }
    if let Value::Number(w) = slot(i, o, WIDTH)? {
        d.push(("width".into(), Data::Number(w)));
    }
    Ok(Data::Object(d))
}

/// A new font object.
fn new_font(i: &mut Interp, name: &str, style: &str, size: f64) -> JsResult<Value> {
    let o = new_plain(i, 10)?;
    i.rooted(&[Value::Object(o)], |i| {
        set_slot(i, o, PAINT, Value::str("font"))?;
        set_slot(i, o, NAME, Value::str(name))?;
        set_slot(i, o, STYLE, Value::str(style))?;
        set_slot(i, o, SIZE, Value::Number(size))?;
        set_open(i, o, "name", Value::str(name))?;
        set_open(i, o, "family", Value::str(name))?;
        set_open(i, o, "style", Value::str(style))?;
        set_open(i, o, "size", Value::Number(size))?;
        set_open(i, o, "substitute", Value::str(""))?;
        Ok(Value::Object(o))
    })
}

/// A font's name, style and size.
fn font_parts(i: &Interp, o: ObjId) -> JsResult<(String, String, f64)> {
    let text = |v: Value, or: &str| match v {
        Value::String(s) => s.to_rust_string(),
        _ => or.to_string(),
    };
    let size = match slot(i, o, SIZE)? {
        Value::Number(n) => n,
        _ => DEFAULT_FONT_SIZE,
    };
    Ok((text(slot(i, o, NAME)?, DEFAULT_FONT), text(slot(i, o, STYLE)?, "REGULAR"), size))
}

fn font_data(name: String, style: String, size: f64) -> Data {
    Data::Object(vec![("name".into(), Data::String(name)), ("style".into(), Data::String(style)), ("size".into(), Data::Number(size))])
}

/// `ScriptUI.newFont(name[, style, size])`.
fn new_font_fn(i: &mut Interp, _: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let name = match arg(args, 0) {
        Value::Undefined | Value::Null => return Err(i.type_error("newFont: give a font name")),
        v => i.to_str(&v)?.to_rust_string(),
    };
    if name.len() > MAX_THEME_BYTES {
        return Err(range(i, &format!("newFont: a font name is at most {MAX_THEME_BYTES} bytes long")));
    }
    let style = match arg(args, 1) {
        Value::Undefined => "REGULAR".to_string(),
        v => {
            let s = i.to_str(&v)?.to_rust_string().to_uppercase();
            if !FONT_STYLES.contains(&s.as_str()) {
                return Err(error(i, "newFont: the style must be REGULAR, BOLD, ITALIC or BOLDITALIC"));
            }
            s
        }
    };
    let size = match arg(args, 2) {
        Value::Undefined => DEFAULT_FONT_SIZE,
        v => {
            let n = i.to_number(&v)?;
            if !(n > 0.0 && n <= MAX_FONT_SIZE) {
                return Err(range(i, &format!("newFont: the size must be above 0 and at most {MAX_FONT_SIZE}")));
            }
            n
        }
    };
    new_font(i, &name, &style, size)
}

/// A new empty path.
fn new_path(i: &mut Interp) -> JsResult<Value> {
    i.reserve_heap(OBJECT_BYTES)?;
    let proto = i.intrinsics.object_proto;
    Ok(Value::Object(i.heap.alloc_object(Object::new(Class::ScriptUiPath(Vec::new()), Some(proto)))))
}

fn path_parts(i: &Interp, v: &Value) -> JsResult<Option<Vec<PathPart>>> {
    let Some(o) = v.as_object() else { return Ok(None) };
    Ok(match &i.object(o)?.class {
        Class::ScriptUiPath(parts) => Some(parts.clone()),
        _ => None,
    })
}

/// The `graphics` object of the element `o`, made the first time it is asked for.
fn graphics_of(i: &mut Interp, o: ObjId) -> JsResult<ObjId> {
    if let Some(g) = object_slot(i, o, GRAPHICS)? {
        return Ok(g);
    }
    let Some(proto) = i.script_ui.as_ref().map(|c| c.graphics_proto) else { return Err(Abrupt::Internal("Window is not installed".into())) };
    i.reserve_heap(OBJECT_BYTES.saturating_add(PROP_BYTES.saturating_mul(12)))?;
    let g = i.heap.alloc_object(Object::new(Class::Ordinary, Some(proto)));
    i.rooted(&[Value::Object(g)], |i| {
        set_slot(i, g, OWNER, Value::Object(o))?;
        for name in [BACKGROUND, FOREGROUND, DISABLED_BACKGROUND, DISABLED_FOREGROUND, POINT, START] {
            set_slot(i, g, name, Value::Null)?;
        }
        let font = new_font(i, DEFAULT_FONT, "REGULAR", DEFAULT_FONT_SIZE)?;
        set_slot(i, g, FONT, font)?;
        let path = new_path(i)?;
        set_slot(i, g, PATH, path)?;
        set_slot(i, o, GRAPHICS, Value::Object(g))
    })?;
    Ok(g)
}

/// The getter of an element's `graphics`.
fn graphics_get(i: &mut Interp, this: Value, _: &[Value], _: bool) -> JsResult<Value> {
    let (o, _) = element(i, &this, "graphics")?;
    Ok(Value::Object(graphics_of(i, o)?))
}

fn new_brush(i: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    graphics_this(i, &this, "newBrush")?;
    let ty = paint_type(i, &arg(args, 0), "newBrush")?;
    new_paint(i, "brush", ty, &arg(args, 1), None, "newBrush")
}

fn new_pen(i: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    graphics_this(i, &this, "newPen")?;
    let ty = paint_type(i, &arg(args, 0), "newPen")?;
    let width = match arg(args, 2) {
        Value::Undefined => 1.0,
        v => {
            let w = i.to_number(&v)?;
            if !(w.is_finite() && w >= 0.0) {
                return Err(range(i, "newPen: the line width must be a finite number of 0 or more"));
            }
            w
        }
    };
    new_paint(i, "pen", ty, &arg(args, 1), Some(width), "newPen")
}

/// Sets the current point, and with `start` the point the figure started at.
fn set_point(i: &mut Interp, g: ObjId, x: f64, y: f64, start: bool) -> JsResult<Value> {
    let p = point(i, x, y)?;
    i.rooted(std::slice::from_ref(&p), |i| {
        set_slot(i, g, POINT, p.clone())?;
        if start {
            let s = point(i, x, y)?;
            set_slot(i, g, START, s)?;
        }
        Ok(p.clone())
    })
}

/// Adds `part` to `g`'s current path. A close right after another close does not change the
/// figure, so it adds nothing.
fn push_part(i: &mut Interp, g: ObjId, part: PathPart, what: &str) -> JsResult<()> {
    // Only an object a script made to look like a graphics object holds no path.
    let held = match object_slot(i, g, PATH)?.map(|p| (p, i.object(p).map(|o| &o.class))) {
        Some((_, Ok(Class::ScriptUiPath(parts)))) if part == PathPart::Close && parts.last() == Some(&PathPart::Close) => return Ok(()),
        Some((path, Ok(Class::ScriptUiPath(parts)))) => (path, parts.iter().map(PathPart::points).sum::<usize>()),
        _ => return Err(i.type_error(&format!("{what}: this is not a ScriptUI graphics object"))),
    };
    let (path, held) = held;
    if held.saturating_add(part.points()) > MAX_PATH_POINTS {
        return Err(range(i, &format!("{what}: a path holds at most {MAX_PATH_POINTS} points")));
    }
    i.reserve_heap(PATH_PART_BYTES)?;
    i.heap.bytes = i.heap.bytes.saturating_add(PATH_PART_BYTES);
    if let Class::ScriptUiPath(parts) = &mut i.object_mut(path)?.class {
        parts.push(part);
    }
    Ok(())
}

fn new_path_fn(i: &mut Interp, this: Value, _: &[Value], _: bool) -> JsResult<Value> {
    let (g, _) = graphics_this(i, &this, "newPath")?;
    let path = new_path(i)?;
    i.rooted(std::slice::from_ref(&path), |i| {
        set_slot(i, g, PATH, path.clone())?;
        set_slot(i, g, POINT, Value::Null)?;
        set_slot(i, g, START, Value::Null)?;
        Ok(path.clone())
    })
}

fn xy(i: &mut Interp, args: &[Value], what: &str) -> JsResult<(f64, f64)> {
    Ok((number_arg(i, &arg(args, 0), &format!("{what}: x"))?, number_arg(i, &arg(args, 1), &format!("{what}: y"))?))
}

fn moveto(i: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let (g, _) = graphics_this(i, &this, "moveto")?;
    let (x, y) = xy(i, args, "moveto")?;
    push_part(i, g, PathPart::Move(x, y), "moveto")?;
    set_point(i, g, x, y, true)
}

fn lineto(i: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let (g, _) = graphics_this(i, &this, "lineto")?;
    let (x, y) = xy(i, args, "lineto")?;
    if matches!(slot(i, g, POINT)?, Value::Null | Value::Undefined) {
        return Err(error(i, "lineto: the path has no current point; call moveto first"));
    }
    push_part(i, g, PathPart::Line(x, y), "lineto")?;
    set_point(i, g, x, y, false)
}

/// The left, top, width and height of `rectPath` or `ellipsePath`, `NaN` for an omitted side.
fn area(i: &mut Interp, args: &[Value], what: &str) -> JsResult<[f64; 4]> {
    let (x, y) = xy(i, args, what)?;
    let mut side = |n: usize, name: &str| -> JsResult<f64> {
        match arg(args, n) {
            Value::Undefined => Ok(f64::NAN),
            v => {
                let s = number_arg(i, &v, &format!("{what}: {name}"))?;
                if s < 0.0 {
                    return Err(range(i, &format!("{what}: the {name} must be 0 or more")));
                }
                Ok(s)
            }
        }
    };
    let w = side(2, "width")?;
    let h = side(3, "height")?;
    Ok([x, y, w, h])
}

fn rect_path(i: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let (g, _) = graphics_this(i, &this, "rectPath")?;
    let r = area(i, args, "rectPath")?;
    push_part(i, g, PathPart::Rect(r), "rectPath")?;
    set_point(i, g, r[0], r[1], true)
}

fn ellipse_path(i: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let (g, _) = graphics_this(i, &this, "ellipsePath")?;
    let r = area(i, args, "ellipsePath")?;
    push_part(i, g, PathPart::Ellipse(r), "ellipsePath")?;
    set_point(i, g, r[0], r[1], true)
}

fn close_path(i: &mut Interp, this: Value, _: &[Value], _: bool) -> JsResult<Value> {
    let (g, _) = graphics_this(i, &this, "closePath")?;
    let start = slot(i, g, START)?;
    if matches!(start, Value::Null | Value::Undefined) {
        return Ok(Value::Undefined);
    }
    push_part(i, g, PathPart::Close, "closePath")?;
    set_slot(i, g, POINT, start)?;
    Ok(Value::Undefined)
}

/// Checks that the `onDraw` of `owner` runs, where `what` may draw.
fn drawing_for(i: &mut Interp, owner: ObjId, what: &str) -> JsResult<()> {
    let element = i.script_ui.as_ref().and_then(|c| c.recording.borrow().as_ref().map(|r| r.element));
    match element {
        Some(e) if e == owner => Ok(()),
        _ => Err(error(i, &format!("{what}: draw in the onDraw of the window or control the graphics object belongs to"))),
    }
}

/// Adds `op`, with `points` path points, to the drawing that is recorded.
fn add_op(i: &mut Interp, op: Data, points: usize, what: &str) -> JsResult<()> {
    let Some(c) = i.script_ui.as_mut() else { return Err(Abrupt::Internal("Window is not installed".into())) };
    if c.draw_ops >= MAX_DRAW_OPS {
        return Err(range(i, &format!("{what}: a dialog's drawings hold at most {MAX_DRAW_OPS} operations")));
    }
    if c.draw_points.saturating_add(points) > MAX_DRAW_POINTS {
        return Err(range(i, &format!("{what}: a dialog's drawings hold at most {MAX_DRAW_POINTS} path points")));
    }
    c.draw_ops += 1;
    c.draw_points += points;
    if let Some(r) = c.recording.borrow_mut().as_mut() {
        r.ops.push(op);
    }
    Ok(())
}

/// The path `fillPath` or `strokePath` paints: the one given, or the current one.
fn path_arg(i: &mut Interp, g: ObjId, v: &Value, what: &str) -> JsResult<Vec<PathPart>> {
    let v = match v {
        Value::Undefined => slot(i, g, PATH)?,
        v => v.clone(),
    };
    match path_parts(i, &v)? {
        Some(parts) => Ok(parts),
        None => Err(i.type_error(&format!("{what}: give a path made with newPath"))),
    }
}

/// `fillPath(brush[, path])` (`op` fill) and `strokePath(pen[, path])` (`op` stroke).
fn paint_path(i: &mut Interp, this: &Value, args: &[Value], (op, paint, what): (&str, &str, &str)) -> JsResult<Value> {
    let (g, owner) = graphics_this(i, this, what)?;
    drawing_for(i, owner, what)?;
    let p = paint_arg(i, &arg(args, 0), paint, what)?;
    let parts = path_arg(i, g, &arg(args, 1), what)?;
    if parts.is_empty() {
        return Ok(Value::Undefined);
    }
    let points = parts.iter().map(PathPart::points).sum();
    let paint = paint_data(i, p)?;
    let path = Data::Array(parts.iter().map(PathPart::data).collect());
    add_op(i, Data::Object(vec![("op".into(), Data::String(op.into())), ("paint".into(), paint), ("path".into(), path)]), points, what)?;
    Ok(Value::Undefined)
}

fn fill_path(i: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    paint_path(i, &this, args, ("fill", "brush", "fillPath"))
}

fn stroke_path(i: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    paint_path(i, &this, args, ("stroke", "pen", "strokePath"))
}

/// A text argument, at most [`MAX_TEXT_BYTES`] long.
fn text_arg(i: &mut Interp, v: &Value, what: &str) -> JsResult<String> {
    let s = i.to_str(v)?;
    if s.len() > MAX_TEXT_BYTES {
        return Err(range(i, &format!("{what}: the text is longer than 16 KiB")));
    }
    let t = s.to_rust_string();
    if t.len() > MAX_TEXT_BYTES {
        return Err(range(i, &format!("{what}: the text is longer than 16 KiB")));
    }
    Ok(t)
}

/// The font argument `v`, or `g`'s font when it is omitted: its name, style and size.
fn font_arg(i: &mut Interp, g: ObjId, v: &Value, what: &str) -> JsResult<(String, String, f64)> {
    let f = match v {
        Value::Undefined => object_slot(i, g, FONT)?,
        v => Some(paint_arg(i, v, "font", what)?),
    };
    match f {
        Some(f) => font_parts(i, f),
        None => Ok((DEFAULT_FONT.into(), "REGULAR".into(), DEFAULT_FONT_SIZE)),
    }
}

fn draw_string(i: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let (g, owner) = graphics_this(i, &this, "drawString")?;
    drawing_for(i, owner, "drawString")?;
    let text = text_arg(i, &arg(args, 0), "drawString")?;
    let pen = paint_arg(i, &arg(args, 1), "pen", "drawString")?;
    let x = number_arg(i, &arg(args, 2), "drawString: x")?;
    let y = number_arg(i, &arg(args, 3), "drawString: y")?;
    let (name, style, size) = font_arg(i, g, &arg(args, 4), "drawString")?;
    if text.is_empty() {
        return Ok(Value::Undefined);
    }
    let paint = paint_data(i, pen)?;
    let op = Data::Object(vec![
        ("op".into(), Data::String("text".into())),
        ("paint".into(), paint),
        ("text".into(), Data::String(text)),
        ("x".into(), Data::Number(x)),
        ("y".into(), Data::Number(y)),
        ("font".into(), font_data(name, style, size)),
    ]);
    add_op(i, op, 0, "drawString")?;
    Ok(Value::Undefined)
}

/// The width and height of `text` in a font of `size` points, wrapped at `bound` pixels.
pub fn measure(text: &str, size: f64, bound: Option<f64>) -> (f64, f64) {
    let (char_w, line_h) = (size * CHAR / DEFAULT_FONT_SIZE, size * LINE / DEFAULT_FONT_SIZE);
    let (mut rows, mut wide) = (0.0f64, 0.0f64);
    for line in text.split('\n') {
        let n = line.strip_suffix('\r').unwrap_or(line).chars().count() as f64;
        match bound {
            Some(b) => {
                let per = (b / char_w).floor().max(1.0);
                rows += (n / per).ceil().max(1.0);
                wide = wide.max(n.min(per) * char_w);
            }
            None => {
                rows += 1.0;
                wide = wide.max(n * char_w);
            }
        }
    }
    (wide, rows * line_h)
}

fn measure_string(i: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let (g, _) = graphics_this(i, &this, "measureString")?;
    let text = text_arg(i, &arg(args, 0), "measureString")?;
    let (_, _, size) = font_arg(i, g, &arg(args, 1), "measureString")?;
    let bound = match arg(args, 2) {
        Value::Undefined => None,
        v => {
            let b = number_arg(i, &v, "measureString: boundingWidth")?;
            if b <= 0.0 {
                return Err(range(i, "measureString: boundingWidth must be above 0"));
            }
            Some(b)
        }
    };
    let (w, h) = measure(&text, size, bound);
    pair(i, w, h, ["width", "height"])
}

fn draw_os_control(i: &mut Interp, this: Value, _: &[Value], _: bool) -> JsResult<Value> {
    let (_, owner) = graphics_this(i, &this, "drawOSControl")?;
    drawing_for(i, owner, "drawOSControl")?;
    if let Some(c) = i.script_ui.as_ref()
        && let Some(r) = c.recording.borrow_mut().as_mut()
        && r.control_at.is_none()
    {
        r.control_at = Some(r.ops.len());
    }
    Ok(Value::Undefined)
}

fn draw_focus_ring(i: &mut Interp, _: Value, _: &[Value], _: bool) -> JsResult<Value> {
    Err(error(i, "drawFocusRing: not available yet"))
}

fn draw_image(i: &mut Interp, _: Value, _: &[Value], _: bool) -> JsResult<Value> {
    Err(error(i, "drawImage: not available yet"))
}

fn get_kept_slot(i: &mut Interp, this: &Value, name: &str, what: &str) -> JsResult<Value> {
    let (g, _) = graphics_this(i, this, what)?;
    slot(i, g, name)
}

/// Sets the brush or pen (`paint`) in `g`'s slot `name`: `null` and `undefined` leave the dialog's
/// own color.
fn set_paint(i: &mut Interp, this: &Value, args: &[Value], (name, paint, what): (&str, &str, &str)) -> JsResult<Value> {
    let (g, _) = graphics_this(i, this, what)?;
    let v = arg(args, 0);
    let kept = match v {
        Value::Undefined | Value::Null => Value::Null,
        v => Value::Object(paint_arg(i, &v, paint, what)?),
    };
    set_slot(i, g, name, kept)?;
    Ok(Value::Undefined)
}

macro_rules! paint_property {
    ($get:ident, $set:ident, $slot:expr, $paint:expr, $what:expr) => {
        fn $get(i: &mut Interp, this: Value, _: &[Value], _: bool) -> JsResult<Value> {
            get_kept_slot(i, &this, $slot, $what)
        }
        fn $set(i: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
            set_paint(i, &this, args, ($slot, $paint, $what))
        }
    };
}

paint_property!(background_get, background_set, BACKGROUND, "brush", "backgroundColor");
paint_property!(foreground_get, foreground_set, FOREGROUND, "pen", "foregroundColor");
paint_property!(disabled_background_get, disabled_background_set, DISABLED_BACKGROUND, "brush", "disabledBackgroundColor");
paint_property!(disabled_foreground_get, disabled_foreground_set, DISABLED_FOREGROUND, "pen", "disabledForegroundColor");

fn font_get(i: &mut Interp, this: Value, _: &[Value], _: bool) -> JsResult<Value> {
    get_kept_slot(i, &this, FONT, "font")
}

/// Sets `font`: `null` and `undefined` give the control its default font again.
fn font_set(i: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let (g, _) = graphics_this(i, &this, "font")?;
    let font = match arg(args, 0) {
        Value::Undefined | Value::Null => new_font(i, DEFAULT_FONT, "REGULAR", DEFAULT_FONT_SIZE)?,
        v => Value::Object(paint_arg(i, &v, "font", "font")?),
    };
    set_slot(i, g, FONT, font)?;
    Ok(Value::Undefined)
}

fn current_path(i: &mut Interp, this: Value, _: &[Value], _: bool) -> JsResult<Value> {
    get_kept_slot(i, &this, PATH, "currentPath")
}

fn current_point(i: &mut Interp, this: Value, _: &[Value], _: bool) -> JsResult<Value> {
    get_kept_slot(i, &this, POINT, "currentPoint")
}

/// Defines the accessor `name` on `on`.
fn accessor(i: &mut Interp, on: ObjId, name: &'static str, get: NativeFn, set: Option<NativeFn>) -> JsResult<()> {
    let g = accessor_native(i, "get ", name, get, 0)?;
    i.temp_roots.push(Value::Object(g));
    let s = match set {
        Some(f) => {
            let s = accessor_native(i, "set ", name, f, 1)?;
            i.temp_roots.push(Value::Object(s));
            Some(s)
        }
        None => None,
    };
    i.define(on, key(name), Prop::Accessor { get: Some(g), set: s, flags: 0 })
}

/// An object holding `SOLID_COLOR` and `THEME_COLOR`, which a script cannot change.
fn paint_types(i: &mut Interp) -> JsResult<ObjId> {
    let o = new_plain(i, 2)?;
    i.temp_roots.push(Value::Object(o));
    data(i, o, "SOLID_COLOR", Value::Number(SOLID_COLOR), ENUMERABLE)?;
    data(i, o, "THEME_COLOR", Value::Number(THEME_COLOR), ENUMERABLE)?;
    i.object_mut(o)?.extensible = false;
    Ok(o)
}

/// Adds the `graphics` getter to the window and control prototypes, the global `ScriptUIGraphics`
/// and `ScriptUI`, and the prototype of `graphics` objects with its methods. The objects made stay
/// in the interpreter's temporary roots until the caller lets them go.
pub(crate) fn install(i: &mut Interp, window_proto: ObjId, control_proto: ObjId) -> JsResult<Installed> {
    let object_proto = i.intrinsics.object_proto;
    i.reserve_heap(OBJECT_BYTES.saturating_mul(4))?;
    let proto = i.heap.alloc_object(Object::new(Class::Ordinary, Some(object_proto)));
    i.temp_roots.push(Value::Object(proto));
    let getter = accessor_native(i, "get ", "graphics", graphics_get, 0)?;
    i.temp_roots.push(Value::Object(getter));
    for on in [window_proto, control_proto] {
        i.define(on, key("graphics"), Prop::Accessor { get: Some(getter), set: None, flags: 0 })?;
    }
    let brush_type = paint_types(i)?;
    let pen_type = paint_types(i)?;
    let methods: [(&'static str, NativeFn, u32); 15] = [
        ("newBrush", new_brush, 2),
        ("newPen", new_pen, 3),
        ("newPath", new_path_fn, 0),
        ("moveto", moveto, 2),
        ("lineto", lineto, 2),
        ("rectPath", rect_path, 4),
        ("ellipsePath", ellipse_path, 4),
        ("closePath", close_path, 0),
        ("fillPath", fill_path, 2),
        ("strokePath", stroke_path, 2),
        ("drawString", draw_string, 5),
        ("measureString", measure_string, 3),
        ("drawOSControl", draw_os_control, 0),
        ("drawFocusRing", draw_focus_ring, 4),
        ("drawImage", draw_image, 5),
    ];
    for (name, f, length) in methods {
        method(i, proto, name, f, length)?;
    }
    data(i, proto, "BrushType", Value::Object(brush_type), 0)?;
    data(i, proto, "PenType", Value::Object(pen_type), 0)?;
    accessor(i, proto, "backgroundColor", background_get, Some(background_set))?;
    accessor(i, proto, "foregroundColor", foreground_get, Some(foreground_set))?;
    accessor(i, proto, "disabledBackgroundColor", disabled_background_get, Some(disabled_background_set))?;
    accessor(i, proto, "disabledForegroundColor", disabled_foreground_get, Some(disabled_foreground_set))?;
    accessor(i, proto, "font", font_get, Some(font_set))?;
    accessor(i, proto, "currentPath", current_path, None)?;
    accessor(i, proto, "currentPoint", current_point, None)?;
    let global = i.global;
    let graphics_class = new_plain(i, 2)?;
    i.temp_roots.push(Value::Object(graphics_class));
    data(i, graphics_class, "BrushType", Value::Object(brush_type), 0)?;
    data(i, graphics_class, "PenType", Value::Object(pen_type), 0)?;
    data(i, global, "ScriptUIGraphics", Value::Object(graphics_class), crate::heap::HIDDEN)?;
    let script_ui = new_plain(i, 2)?;
    i.temp_roots.push(Value::Object(script_ui));
    let styles = new_plain(i, FONT_STYLES.len())?;
    i.temp_roots.push(Value::Object(styles));
    for s in FONT_STYLES {
        data(i, styles, s, Value::str(s), ENUMERABLE)?;
    }
    i.object_mut(styles)?.extensible = false;
    data(i, script_ui, "FontStyle", Value::Object(styles), 0)?;
    let new_font_f = native(i, "newFont", new_font_fn, 3, NativeKind::Plain, false)?;
    i.temp_roots.push(Value::Object(new_font_f));
    data(i, script_ui, "newFont", Value::Object(new_font_f), crate::heap::HIDDEN)?;
    data(i, global, "ScriptUI", Value::Object(script_ui), crate::heap::HIDDEN)?;
    Ok(Installed { proto, getter })
}

/// The draw state `onDraw` is given: every key, button, focus and pointer state false.
fn draw_state(i: &mut Interp) -> JsResult<Value> {
    const STATES: [&str; 12] = [
        "altKeyPressed",
        "capsLockKeyPressed",
        "cmdKeyPressed",
        "ctrlKeyPressed",
        "hasFocus",
        "leftButtonPressed",
        "middleButtonPressed",
        "mouseOver",
        "numLockKeyPressed",
        "optKeyPressed",
        "rightButtonPressed",
        "shiftKeyPressed",
    ];
    let o = new_plain(i, STATES.len())?;
    i.rooted(&[Value::Object(o)], |i| {
        for s in STATES {
            data(i, o, s, Value::Bool(false), ENUMERABLE)?;
        }
        Ok(Value::Object(o))
    })
}

/// The shown elements of the dialog `win` in its order, as far as the limits on its controls and
/// nesting reach (the description refuses a dialog past them): an element whose `visible` is false
/// is left out with every element in it.
fn elements(i: &mut Interp, win: ObjId) -> JsResult<Vec<ObjId>> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut stack = vec![(Value::Object(win), 0usize)];
    while let Some((v, depth)) = stack.pop() {
        i.use_fuel()?;
        let Some((o, _)) = kind_of(i, &v)? else { continue };
        if !seen.insert(o) || out.len() > MAX_CONTROLS || depth > MAX_DEPTH {
            continue;
        }
        if depth > 0 && !i.get_value(&v, &key("visible"))?.truthy() {
            continue;
        }
        out.push(o);
        let children = kids_of(i, o)?;
        i.temp_roots.extend(children.iter().cloned());
        for kid in children.into_iter().rev() {
            stack.push((kid, depth + 1));
        }
    }
    Ok(out)
}

/// Is the element `o` of the dialog `win` shown now: it and every container it is in are visible,
/// and it is still in the dialog? An earlier `onDraw` may have hidden or removed it.
fn shown(i: &mut Interp, o: ObjId, win: ObjId) -> JsResult<bool> {
    let mut at = o;
    for _ in 0..=MAX_DEPTH {
        i.use_fuel()?;
        if !i.get_value(&Value::Object(at), &key("visible"))?.truthy() {
            return Ok(false);
        }
        if at == win {
            return Ok(true);
        }
        let Some(p) = object_slot(i, at, PARENT)? else { return Ok(false) };
        if !kids_of(i, p)?.iter().any(|k| k.as_object() == Some(at)) {
            return Ok(false);
        }
        at = p;
    }
    Ok(false)
}

/// Runs the `onDraw` of each visible element of the dialog `win` that has one. → what each drew,
/// by element. An `onDraw` that throws gives its error; a limit or an internal fault ends the run.
/// The caller roots the window, owns the traversal roots added here, and suspends any outer recording.
pub(crate) fn run_draws(i: &mut Interp, win: ObjId) -> JsResult<HashMap<ObjId, Drawn>> {
    let outer_budget = i.script_ui.as_mut().map(|c| (std::mem::take(&mut c.draw_ops), std::mem::take(&mut c.draw_points)));
    let r = (|| {
        let all = elements(i, win)?;
        let mut drawn = HashMap::new();
        for o in all {
            let f = i.get_value(&Value::Object(o), &key("onDraw"))?;
            if !i.is_callable(&f) {
                continue;
            }
            let shown = i.rooted(std::slice::from_ref(&f), |i| shown(i, o, win))?;
            if !shown {
                continue;
            }
            i.temp_roots.push(f.clone());
            let state = draw_state(i)?;
            i.temp_roots.push(state.clone());
            let spent = i.script_ui.as_ref().map(|c| (c.draw_ops, c.draw_points));
            let before = i.script_ui.as_ref().and_then(|c| c.recording.replace(Some(Recording { element: o, ops: Vec::new(), control_at: None })));
            let r = i.call(&f, &Value::Object(o), &[state]);
            let rec = i.script_ui.as_ref().and_then(|c| c.recording.replace(before));
            match r {
                Ok(_) => {
                    let (ops, control_at) = rec.map_or((Vec::new(), None), |r| (r.ops, r.control_at));
                    drawn.insert(o, Drawn { ops, control_at, error: None });
                }
                Err(Abrupt::Throw(v)) => {
                    // The failed drawing is not kept, so what it recorded no longer counts.
                    if let (Some(c), Some((ops, points))) = (i.script_ui.as_mut(), spent) {
                        c.draw_ops = ops;
                        c.draw_points = points;
                    }
                    let mut message = i.describe_prefix(&v, MAX_ERROR_BYTES);
                    i.passing = Value::Undefined;
                    i.throw_site = None;
                    i.thrown_mark = None;
                    if message.len() > MAX_ERROR_BYTES {
                        let mut cut = MAX_ERROR_BYTES;
                        while !message.is_char_boundary(cut) {
                            cut -= 1;
                        }
                        message.truncate(cut);
                    }
                    drawn.insert(o, Drawn { ops: Vec::new(), control_at: None, error: Some(message) });
                }
                Err(e) => return Err(e),
            }
        }
        Ok(drawn)
    })();
    if let (Some(c), Some((ops, points))) = (i.script_ui.as_mut(), outer_budget) {
        c.draw_ops = ops;
        c.draw_points = points;
    }
    r
}

/// The `graphics` part of the element `o`'s description: its colors, its font and what its
/// `onDraw` drew. `None` for an element whose `graphics` was never read and that has no `onDraw`.
pub(crate) fn describe(i: &Interp, o: ObjId, drawn: Option<&Drawn>) -> JsResult<Option<Data>> {
    let g = object_slot(i, o, GRAPHICS)?;
    if g.is_none() && drawn.is_none() {
        return Ok(None);
    }
    let paint = |name: &str| -> JsResult<Data> {
        match g.map(|g| slot(i, g, name)).transpose()?.and_then(|v| v.as_object()) {
            Some(p) => paint_data(i, p),
            None => Ok(Data::Null),
        }
    };
    let font = match g.map(|g| object_slot(i, g, FONT)).transpose()?.flatten() {
        Some(f) => {
            let (name, style, size) = font_parts(i, f)?;
            font_data(name, style, size)
        }
        None => font_data(DEFAULT_FONT.into(), "REGULAR".into(), DEFAULT_FONT_SIZE),
    };
    let drawing = match drawn {
        Some(d) => Data::Object(vec![
            ("ops".into(), Data::Array(d.ops.clone())),
            ("control".into(), Data::Number(d.control_at.map_or(-1.0, |n| n as f64))),
            ("error".into(), d.error.clone().map_or(Data::Null, Data::String)),
        ]),
        None => Data::Null,
    };
    Ok(Some(Data::Object(vec![
        ("background".into(), paint(BACKGROUND)?),
        ("foreground".into(), paint(FOREGROUND)?),
        ("disabledBackground".into(), paint(DISABLED_BACKGROUND)?),
        ("disabledForeground".into(), paint(DISABLED_FOREGROUND)?),
        ("font".into(), font),
        ("drawing".into(), drawing),
    ])))
}
