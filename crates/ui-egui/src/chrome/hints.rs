use super::status_bar::ANIMATED_ZOOM_HINT;
use super::{Cow, Ui, VectorcraftApp, menus};
use craft::behavior::IconId;
use craft::theme::ControlSize;
use craft::ui::bars::{Bar, BarBackgroundPress, BarKind};
use craft::ui::contract::{Props as _, Show as _, ShowContainer as _};
use craft::ui::display::{Elide, Icon, Text};
use craft::ui::primitives::IconSpec;
use craft::ui::style::Span;

// PLAN: assumed `SlotKey` is a `&'static str` alias exported by the framework's layout module (hub-w1's slots).
/// The key of the bottom slot that holds the hint bar.
pub const HINT_SLOT: craft::ui::runtime::env::SlotKey = "hints";

/// The hint of the Selection tool while a selected Repeater shows its handles.
const REPEATER_HANDLES_HINT: &str = "selection.repeater";

/// The hint of the Reflect tool while Draw the Reflect Axis with One Drag is on.
const REFLECT_AXIS_HINT: &str = "reflect.axis";

/// The hint of the Rotate tool while a drag turns the selected objects.
const ROTATE_DRAG_HINT: &str = "rotate.drag";

/// The hint of the Rotate tool while a drag turns only their bounding box.
const ROTATE_DRAG_BOX_HINT: &str = "rotate.drag.box";

/// The hint of the Rotate tool while a drag has no bounding box for B to turn: one of the reference point, a layer, a
/// ruler guide or a part of a symbol.
const ROTATE_NO_BOX_HINT: &str = "rotate.drag.noBox";

/// What the gestures of `tool` do, as (text, bold) segments with the gestures bold and a `|` between two of them.
/// A hint describes the tool with its default options.
/// Keys are written as shortcuts are ("Alt+Click"); [`shown_segments`] names them for the platform.
fn hint_for(tool: &str) -> Option<&'static [(&'static str, bool)]> {
    Some(match tool {
        "dimension" => &[
            ("Drag", true),
            (" out from a highlighted edge to place its dimension  |  ", false),
            ("Click", true),
            (" two points, then move and click to place an aligned, horizontal or vertical dimension  |  ", false),
            ("Alt+Click", true),
            (" a path, then move and click to place its overall width or height  |  ", false),
            ("Esc", true),
            (" cancels  |  Double-click the tool for options", false),
        ],
        "selection" => &[
            ("Click", true),
            (" the object to select  |  ", false),
            ("Shift+Click", true),
            (" to select multiple objects  |  ", false),
            ("Alt+Drag", true),
            (" the object to duplicate", false),
            ("  |  ", false),
            ("E", true),
            (" while dragging a selection box to switch between touched and enclosed objects", false),
        ],
        REPEATER_HANDLES_HINT => &[
            ("Click", true),
            (" the object to select  |  ", false),
            ("Shift+Drag", true),
            (" the spacing handle to change the horizontal and vertical spacing by the same distance  |  ", false),
            ("Shift+Click", true),
            (" to select multiple objects  |  ", false),
            ("Alt+Drag", true),
            (" the object to duplicate", false),
            ("  |  ", false),
            ("E", true),
            (" while dragging a selection box to switch between touched and enclosed objects", false),
        ],
        "directSelection" => &[
            ("Click", true),
            (" an anchor or path segment to select it  |  ", false),
            ("Drag", true),
            (" to move  |  ", false),
            ("Shift+Click", true),
            (" to add", false),
        ],
        "groupSelection" => &[
            ("Click", true),
            (" an object in a group to select it  |  ", false),
            ("Click again", true),
            (" to add the group it is in  |  ", false),
            ("Shift+Click", true),
            (" to add", false),
        ],
        vectorcraft_tools::shared::ID => &[
            ("Click", true),
            (" a point or edge to select it in every shape that shares it  |  ", false),
            ("Drag", true),
            (" to move or bend them together, with the points on their edges, or from a fill to move what is selected  |  ", false),
            ("Shift+Click", true),
            (" to add or remove  |  ", false),
            ("Alt+Click", true),
            (" to add a point  |  ", false),
            ("Cmd+Click", true),
            (" to delete one  |  ", false),
            ("Shift+Drag", true),
            (" to constrain", false),
        ],
        vectorcraft_tools::select_by_path::ID => &[
            ("Drag", true),
            (" across objects to select  |  ", false),
            ("Click", true),
            (" to select one  |  ", false),
            ("Shift+Drag", true),
            (" to toggle  |  ", false),
            ("Alt+Drag", true),
            (" to remove  |  ", false),
            ("Alt+Shift+Drag", true),
            (" to add  |  ", false),
            ("Esc", true),
            (" cancels", false),
        ],
        "pen" => &[
            ("Click", true),
            (" to add a corner point  |  ", false),
            ("Drag", true),
            (" to add a smooth point  |  ", false),
            ("Click the first point", true),
            (" to close  |  ", false),
            ("Enter", true),
            (" to finish", false),
        ],
        "curvature" => &[
            ("Click", true),
            (" to add smooth points  |  ", false),
            ("Double-click", true),
            (" to toggle corner  |  ", false),
            ("Esc", true),
            (" to finish", false),
        ],
        "addAnchor" => {
            &[("Click", true), (" a path to add an anchor point  |  ", false), ("Alt+Click", true), (" an anchor point to remove it", false)]
        }
        "deleteAnchor" => {
            &[("Click", true), (" an anchor point to remove it  |  ", false), ("Alt+Click", true), (" a path to add an anchor point", false)]
        }
        "anchorPoint" => &[
            ("Click", true),
            (" a smooth point to make it a corner  |  ", false),
            ("Drag", true),
            (" a point to pull out its handles  |  ", false),
            ("Drag a handle", true),
            (" to move it on its own", false),
        ],
        vectorcraft_tools::quickpen::ID => &[
            ("Click", true),
            (" to add a point  |  ", false),
            ("Alt", true),
            (" pressed and let go on its own switches between lines and arcs  |  ", false),
            ("C", true),
            (" flips the arc  |  ", false),
            ("Up/Down", true),
            (" choose its side  |  ", false),
            ("Shift+Arrow", true),
            (" nudges  |  ", false),
            ("Click the first point", true),
            (" to close  |  ", false),
            ("Enter", true),
            (" to finish", false),
        ],
        vectorcraft_tools::addons::smart_pen::ID => &[
            ("Click", true),
            (" to add a point  |  ", false),
            ("Drag", true),
            (" to add a smooth point  |  ", false),
            ("Tab", true),
            (" to make the last segment straight or curved  |  ", false),
            ("Enter", true),
            (" to finish", false),
        ],
        "type" | "verticalType" => &[
            ("Click", true),
            (" to create point type  |  ", false),
            ("Drag", true),
            (" to create area type  |  ", false),
            ("Esc", true),
            (" to exit editing", false),
        ],
        "areaType" | "verticalAreaType" => &[
            ("Click", true),
            (" a closed path to type inside it  |  ", false),
            ("Alt+Click", true),
            (" to type along it  |  ", false),
            ("Esc", true),
            (" to exit editing", false),
        ],
        "typeOnPath" | "verticalTypeOnPath" => &[
            ("Click", true),
            (" a path to type along it  |  ", false),
            ("Alt+Click", true),
            (" to type inside a closed path  |  ", false),
            ("Esc", true),
            (" to exit editing", false),
        ],
        vectorcraft_tools::touchtype::ID => &[
            ("Click", true),
            (" a character to select it  |  ", false),
            ("Drag", true),
            (" to move it  |  ", false),
            ("Drag a handle", true),
            (" to scale or rotate it", false),
        ],
        "magicWand" => &[
            ("Click", true),
            (" an object to select similar ones  |  ", false),
            ("Shift+Click", true),
            (" to add  |  ", false),
            ("Alt+Click", true),
            (" to remove  |  ", false),
            ("Double-click the tool", true),
            (" for options", false),
        ],
        "lasso" => &[
            ("Drag", true),
            (" around anchor points to select them  |  ", false),
            ("Shift+Drag", true),
            (" to add  |  ", false),
            ("Alt+Drag", true),
            (" to remove", false),
        ],
        vectorcraft_tools::addons::enclosing_lasso::ID => &[
            ("Drag", true),
            (" around whole objects to select them  |  ", false),
            ("Shift+Drag", true),
            (" to add  |  ", false),
            ("Alt+Drag", true),
            (" to remove", false),
        ],
        vectorcraft_tools::addons::polygonal_lasso::ID => &[
            ("Click", true),
            (" to set the corners of a loop around anchor points  |  ", false),
            ("Double-click", true),
            (" to close it  |  ", false),
            ("Delete", true),
            (" to remove the last corner", false),
        ],
        "lineSegment" => &[
            ("Drag", true),
            (" to draw  |  ", false),
            ("Shift+Drag", true),
            (" in 45° steps  |  ", false),
            ("Alt+Drag", true),
            (" from center  |  ", false),
            ("Click", true),
            (" for exact size", false),
        ],
        vectorcraft_tools::connector::ID => &[
            ("Drag", true),
            (" from one outline to another to attach the connector there, or inside a shape to attach to the whole shape  |  ", false),
            ("Drag", true),
            (" a free end of a selected connector to attach it, or a dot on it to move that part of it  |  ", false),
            ("Cmd+Drag", true),
            (" an attached end to attach it elsewhere  |  ", false),
            ("Esc", true),
            (" cancels", false),
        ],
        "arc" => &[
            ("Drag", true),
            (" to draw  |  ", false),
            ("Up or Down", true),
            (" while dragging to change the curve  |  ", false),
            ("C", true),
            (" while dragging to open or close it  |  ", false),
            ("Click", true),
            (" for exact size", false),
        ],
        "spiral" => &[
            ("Drag", true),
            (" to draw  |  ", false),
            ("Up or Down", true),
            (" while dragging to change the number of segments  |  ", false),
            ("Click", true),
            (" for exact size", false),
        ],
        "rectangularGrid" | "polarGrid" => &[
            ("Drag", true),
            (" to draw  |  ", false),
            ("Shift+Drag", true),
            (" to constrain proportions  |  ", false),
            ("Alt+Drag", true),
            (" from center  |  ", false),
            ("Arrow keys", true),
            (" while dragging to change the number of dividers  |  ", false),
            ("Click", true),
            (" for exact size", false),
        ],
        vectorcraft_tools::three_point_arc::ID => &[
            ("Click", true),
            (" the two ends, then a point to shape the arc  |  ", false),
            ("Shift+Click", true),
            (" to set the second end in 45° steps  |  ", false),
            ("Esc", true),
            (" to start over  |  ", false),
            ("Double-click the tool", true),
            (" for options", false),
        ],
        "rectangle" | "roundedRectangle" | "ellipse" => &[
            ("Drag", true),
            (" to draw  |  ", false),
            ("Shift+Drag", true),
            (" to constrain proportions  |  ", false),
            ("Alt+Drag", true),
            (" from center  |  ", false),
            ("Click", true),
            (" for exact size", false),
        ],
        "polygon" | "star" => &[
            ("Drag", true),
            (" from the center to draw  |  ", false),
            ("Shift+Drag", true),
            (" to keep it upright  |  ", false),
            ("Up or Down", true),
            (" while dragging to change the number of sides or points  |  ", false),
            ("Click", true),
            (" for exact size", false),
        ],
        vectorcraft_tools::circle::ID => &[
            ("Drag", true),
            (" to draw  |  ", false),
            ("Click", true),
            (" two points to draw a circle, or press the second and drag to a third  |  ", false),
            ("Type", true),
            (" a size after the first point  |  ", false),
            ("Tab", true),
            (" for the angle  |  ", false),
            ("Shift+Drag", true),
            (" in 45° steps  |  ", false),
            ("Double-click the tool", true),
            (" for options", false),
        ],
        vectorcraft_tools::curvature_circle::ID => &[
            ("Click", true),
            (" a curve to draw the circle that fits it there  |  ", false),
            ("Shift+Click", true),
            (" for the other side of the curve  |  ", false),
            ("Double-click the tool", true),
            (" for options", false),
        ],
        "flare" => &[
            ("Drag", true),
            (" to draw the center, then click to place the other end  |  ", false),
            ("Up or Down", true),
            (" while dragging to change the number of rays  |  ", false),
            ("Click", true),
            (" for options", false),
        ],
        "paintbrush" => &[
            ("Drag", true),
            (" to paint a stroke  |  ", false),
            ("Alt", true),
            (" as you release to close the path  |  ", false),
            ("Double-click the tool", true),
            (" for options", false),
        ],
        "blobBrush" => &[
            ("Drag", true),
            (" to paint a filled shape  |  ", false),
            ("Shift+Drag", true),
            (" to paint level or upright  |  ", false),
            ("Alt+Drag", true),
            (" to smooth selected paths  |  ", false),
            ("Double-click the tool", true),
            (" for options", false),
        ],
        "shaper" => &[
            ("Drag", true),
            (" to sketch a line, rectangle, ellipse or polygon  |  ", false),
            ("Scribble", true),
            (" over shapes to merge or remove their areas  |  ", false),
            ("Click", true),
            (" a merged shape to select it", false),
        ],
        "pencil" => &[
            ("Drag", true),
            (" to draw a path  |  ", false),
            ("Shift+Drag", true),
            (" to draw a straight line in 45° steps  |  ", false),
            ("Double-click the tool", true),
            (" for options", false),
        ],
        "smooth" => &[("Drag", true), (" along a selected path to smooth it  |  ", false), ("Double-click the tool", true), (" for options", false)],
        "pathEraser" => &[("Drag", true), (" along a selected path to erase that part of it", false)],
        "join" => &[
            ("Drag", true),
            (" over the ends of open paths to join them  |  ", false),
            ("Drag", true),
            (" over ends that cross to trim and join them", false),
        ],
        "eraser" => &[
            ("Drag", true),
            (" over art to erase it  |  ", false),
            ("Shift+Drag", true),
            (" in 45° steps  |  ", false),
            ("Alt+Drag", true),
            (" to erase inside a rectangle  |  ", false),
            ("Double-click the tool", true),
            (" for options", false),
        ],
        "scissors" => &[
            ("Click", true),
            (" a path to split it there  |  ", false),
            ("Alt+Click", true),
            (" a path to add an anchor point  |  ", false),
            ("Shift+Alt+Click", true),
            (" to also cut the width profile", false),
        ],
        "knife" => &[
            ("Drag", true),
            (" across shapes to cut them  |  ", false),
            ("Alt+Drag", true),
            (" to cut along a straight line  |  ", false),
            ("Alt+Shift+Drag", true),
            (" in 45° steps", false),
        ],
        vectorcraft_tools::addons::trim::ID => &[
            ("Click", true),
            (" part of a path to remove it up to the next crossings  |  ", false),
            ("Drag", true),
            (" across parts to remove them  |  ", false),
            ("Alt+Drag", true),
            (" to remove the parts a rectangle touches", false),
        ],
        "mirrorCut" => &[
            ("Drag", true),
            (" the axis across selected paths to cut and mirror them  |  ", false),
            ("Alt", true),
            (" as you release to keep the other side  |  ", false),
            ("Esc", true),
            (" cancels", false),
        ],
        "lineCut" => &[
            ("Drag", true),
            (" across selected paths to cut them along a line  |  ", false),
            ("Shift+Drag", true),
            (" in 45° steps  |  ", false),
            ("Esc", true),
            (" cancels", false),
        ],
        "rectCut" => &[
            ("Drag", true),
            (" over selected paths to crop them to a rectangle  |  ", false),
            ("Shift+Drag", true),
            (" to constrain proportions  |  ", false),
            ("Alt+Drag", true),
            (" from center  |  ", false),
            ("Esc", true),
            (" cancels", false),
        ],
        "reshape" => &[
            ("Click", true),
            (" a selected path to set the point that moves  |  ", false),
            ("Shift+Click", true),
            (" to add or remove more  |  ", false),
            ("Drag", true),
            (" a point to stretch the path", false),
        ],
        "freeTransform" => &[
            ("Drag a handle", true),
            (" to transform the selection  |  ", false),
            ("Drag outside a corner", true),
            (" to rotate it in the Free Transform mode  |  ", false),
            ("Cmd", true),
            (" while dragging a handle to distort or shear", false),
        ],
        "rotate" => &[
            ("Click", true),
            (" to set the reference point  |  ", false),
            ("Drag", true),
            (" to transform  |  ", false),
            ("B", true),
            (" while dragging to turn only the bounding box  |  ", false),
            ("Alt+Click", true),
            (" for exact values", false),
        ],
        "reflect" | "scale" | "shear" | ROTATE_NO_BOX_HINT => &[
            ("Click", true),
            (" to set the reference point  |  ", false),
            ("Drag", true),
            (" to transform  |  ", false),
            ("Alt+Click", true),
            (" for exact values", false),
        ],
        ROTATE_DRAG_HINT => &[
            ("B", true),
            (" to turn only the bounding box  |  ", false),
            ("Shift", true),
            (" to turn in steps  |  ", false),
            ("Alt", true),
            (" to turn a copy  |  ", false),
            ("Esc", true),
            (" to cancel", false),
        ],
        ROTATE_DRAG_BOX_HINT => &[
            ("B", true),
            (" to turn the artwork again  |  ", false),
            ("Shift", true),
            (" to turn in steps  |  ", false),
            ("Esc", true),
            (" to cancel", false),
        ],
        REFLECT_AXIS_HINT => &[
            ("Drag", true),
            (" along the line to reflect across  |  ", false),
            ("Alt", true),
            (" as you release to reflect a copy  |  ", false),
            ("Click", true),
            (" to set the reference point  |  ", false),
            ("Alt+Click", true),
            (" for exact values", false),
        ],
        "shapeBuilder" => &[
            ("Drag", true),
            (" across areas of selected paths to merge them  |  ", false),
            ("Shift+Drag", true),
            (" to merge the areas a rectangle touches  |  ", false),
            ("Alt+Click", true),
            (" to remove an area  |  ", false),
            ("Double-click the tool", true),
            (" for options", false),
        ],
        "fillArea" => {
            &[("Click", true), (" an area that paths enclose to fill it  |  ", false), ("Double-click the tool", true), (" for options", false)]
        }
        "livePaintBucket" => &[
            ("Click or drag", true),
            (" over areas to paint them  |  ", false),
            ("Shift+Click", true),
            (" to paint strokes instead of fills, or the other way around  |  ", false),
            ("Alt+Click", true),
            (" an object to pick up its paint  |  ", false),
            ("Double-click the tool", true),
            (" for options", false),
        ],
        "livePaintSelection" => &[
            ("Click", true),
            (" part of a Live Paint group to select it  |  ", false),
            ("Shift+Click", true),
            (" to add or remove more  |  ", false),
            ("Drag", true),
            (" to select the parts a rectangle touches  |  ", false),
            ("Double-click the tool", true),
            (" for options", false),
        ],
        "perspectiveGrid" => &[
            ("Drag", true),
            (" the grid's handles to change it  |  ", false),
            ("Click", true),
            (" a face of the plane widget to draw on that plane  |  ", false),
            ("Double-click the tool", true),
            (" for options", false),
        ],
        "mesh" => &[
            ("Click", true),
            (" a filled object to add a mesh point  |  ", false),
            ("Drag", true),
            (" a mesh point or its handles to reshape the mesh  |  ", false),
            ("Alt+Click", true),
            (" a mesh point to remove it", false),
        ],
        "measure" => &[("Drag", true), (" between two points to measure  |  ", false), ("Shift+Drag", true), (" in 45° steps", false)],
        vectorcraft_tools::addons::measure_inspect::ID => &[
            ("Drag", true),
            (" between two points to measure  |  ", false),
            ("Shift+Drag", true),
            (" in 45° steps  |  ", false),
            ("Point at a path", true),
            (" to read its lengths and area  |  ", false),
            ("Shift", true),
            (" over a curve to see its normals  |  ", false),
            ("Alt", true),
            (" for the one at the pointer  |  ", false),
            ("Double-click the tool", true),
            (" for options", false),
        ],
        "objectsOnPath" => &[
            ("Click", true),
            (" a path to attach the selected objects to it  |  ", false),
            ("Drag", true),
            (" a selected group's handles to rotate, space or move its objects  |  ", false),
            ("Double-click the tool", true),
            (" for options", false),
        ],
        "fitTextToPath" => &[
            ("Click", true),
            (" on a path or at a distance from it to run the selected text along it there  |  ", false),
            ("Esc", true),
            (" to go back to the last tool", false),
        ],
        "symbolSprayer" => &[
            ("Click or drag", true),
            (" to spray symbols  |  ", false),
            ("Alt+Drag", true),
            (" to remove them  |  ", false),
            ("[ or ]", true),
            (" to size the brush  |  ", false),
            ("Double-click the tool", true),
            (" for options", false),
        ],
        "symbolShifter" => &[
            ("Drag", true),
            (" over symbols to move them  |  ", false),
            ("Shift+Click", true),
            (" to bring them forward  |  ", false),
            ("Alt+Shift+Click", true),
            (" to send them backward  |  ", false),
            ("[ or ]", true),
            (" to size the brush", false),
        ],
        "symbolScruncher" => &[
            ("Click or drag", true),
            (" over symbols to pull them together  |  ", false),
            ("Alt+Drag", true),
            (" to push them apart  |  ", false),
            ("[ or ]", true),
            (" to size the brush", false),
        ],
        "symbolSizer" => &[
            ("Click or drag", true),
            (" over symbols to enlarge them  |  ", false),
            ("Alt+Drag", true),
            (" to shrink them  |  ", false),
            ("[ or ]", true),
            (" to size the brush", false),
        ],
        "symbolSpinner" => {
            &[("Drag", true), (" over symbols to turn them with the pointer  |  ", false), ("[ or ]", true), (" to size the brush", false)]
        }
        "symbolStainer" => &[
            ("Click or drag", true),
            (" over symbols to tint them with the fill color  |  ", false),
            ("Alt+Drag", true),
            (" to reduce the tint  |  ", false),
            ("[ or ]", true),
            (" to size the brush", false),
        ],
        "symbolScreener" => &[
            ("Click or drag", true),
            (" over symbols to make them more transparent  |  ", false),
            ("Alt+Drag", true),
            (" to make them more opaque  |  ", false),
            ("[ or ]", true),
            (" to size the brush", false),
        ],
        "symbolStyler" => &[
            ("Click or drag", true),
            (" over symbols to apply the fill of the style selected in the Graphic Styles panel  |  ", false),
            ("Alt+Drag", true),
            (" to reduce the style  |  ", false),
            ("[ or ]", true),
            (" to size the brush", false),
        ],
        "columnGraph" | "stackedColumnGraph" | "barGraph" | "stackedBarGraph" | "lineGraph" | "areaGraph" | "scatterGraph" | "pieGraph"
        | "radarGraph" => &[
            ("Drag", true),
            (" to draw  |  ", false),
            ("Shift+Drag", true),
            (" to constrain proportions  |  ", false),
            ("Alt+Drag", true),
            (" from center  |  ", false),
            ("Click", true),
            (" for exact size", false),
        ],
        "slice" => &[
            ("Drag", true),
            (" to draw  |  ", false),
            ("Shift+Drag", true),
            (" to constrain proportions  |  ", false),
            ("Alt+Drag", true),
            (" from center", false),
        ],
        "sliceSelection" => &[
            ("Click", true),
            (" a slice to select it  |  ", false),
            ("Drag", true),
            (" to move  |  ", false),
            ("Double-click", true),
            (" for options  |  ", false),
            ("Delete", true),
            (" to remove the selected slices", false),
        ],
        "rotateView" => &[
            ("Drag", true),
            (" to turn the view  |  ", false),
            ("Shift+Drag", true),
            (" in 15° steps  |  ", false),
            ("Double-click", true),
            (" the canvas or the tool to reset the rotation  |  ", false),
            ("Esc", true),
            (" also resets it", false),
        ],
        "printTiling" => {
            &[("Drag", true), (" to move the printed pages  |  ", false), ("Double-click", true), (" the canvas or the tool to put them back", false)]
        }
        vectorcraft_tools::addons::contour::ID => &[
            ("Drag", true),
            (" away from a selected shape's edge for a larger copy, or inward for a smaller one  |  ", false),
            ("Shift+Drag", true),
            (" by whole points", false),
        ],
        vectorcraft_tools::addons::box3d::ID => &[
            ("Drag", true),
            (" to draw  |  ", false),
            ("Shift+Drag", true),
            (" to constrain proportions  |  ", false),
            ("Alt+Drag", true),
            (" from center  |  ", false),
            ("Arrow keys", true),
            (" while dragging to turn a 3D box", false),
        ],
        vectorcraft_tools::addons::anchor_eraser::ID => &[
            ("Drag", true),
            (" over selected paths to remove anchor points they can do without  |  ", false),
            ("Alt+Drag", true),
            (" to remove more  |  ", false),
            ("[ or ]", true),
            (" to size the brush  |  ", false),
            ("Double-click the tool", true),
            (" for options", false),
        ],
        vectorcraft_tools::addons::extend_path::ID => &[
            ("Drag", true),
            (" an end of an open path to make it longer or shorter  |  ", false),
            ("E", true),
            (" to switch between a line, a curve and an arc  |  ", false),
            ("Double-click the tool", true),
            (" for options", false),
        ],
        vectorcraft_tools::addons::parametric_shape::ID => &[
            ("Drag", true),
            (" from the center to draw  |  ", false),
            ("Click", true),
            (" a parametric shape to show its handles  |  ", false),
            ("Double-click", true),
            (" to place one with the last settings", false),
        ],
        vectorcraft_tools::addons::corner_tool::ID => &[
            ("Click", true),
            (" a corner point to cut it  |  ", false),
            ("Drag", true),
            (" to size the cut  |  ", false),
            ("Double-click", true),
            (" a cut corner to restore it", false),
        ],
        vectorcraft_tools::addons::slide_anchor::ID => &[
            ("Drag", true),
            (" an anchor point along its path  |  ", false),
            ("Shift+Drag", true),
            (" to stop where the path runs in a 45° direction", false),
        ],
        vectorcraft_tools::addons::shared_edge::ID => &[
            ("Click", true),
            (" between two matching anchors to merge the edges there  |  ", false),
            ("Shift+Click", true),
            (" to follow the upper path  |  ", false),
            ("Alt+Click", true),
            (" to follow the lower path", false),
        ],
        vectorcraft_tools::addons::tangent_circle::ID => &[
            ("Click", true),
            (" two path segments for a circle that touches both  |  ", false),
            ("Drag", true),
            (" from the second to set the radius  |  ", false),
            ("Esc", true),
            (" to start over", false),
        ],
        vectorcraft_tools::addons::parallel_offset::ID => &[
            ("Click", true),
            (" a curve, move to a side, click again to create the offset  |  ", false),
            ("Up/Down", true),
            (" to change the distance (", false),
            ("Shift", true),
            (" for 10 steps)  |  ", false),
            ("Esc", true),
            (" to let go of the curve", false),
        ],
        "hand" => &[("Drag", true), (" to pan the view", false)],
        "zoom" => &[
            ("Click", true),
            (" to zoom in  |  ", false),
            ("Alt+Click", true),
            (" to zoom out  |  ", false),
            ("Drag", true),
            (" to zoom into an area", false),
        ],
        ANIMATED_ZOOM_HINT => &[
            ("Click", true),
            (" to zoom in  |  ", false),
            ("Alt+Click", true),
            (" to zoom out  |  ", false),
            ("Drag", true),
            (" right or left to zoom in or out  |  ", false),
            ("Hold", true),
            (" to keep zooming", false),
        ],
        "eyedropper" => &[
            ("Click", true),
            (" an object to copy its attributes  |  ", false),
            ("Alt+Click", true),
            (" to apply the selection's to it  |  ", false),
            ("Shift+Click", true),
            (" to sample a color", false),
        ],
        "gradient" => &[("Drag", true), (" across a selected object to set the gradient direction", false)],
        "artboard" => &[
            ("Click", true),
            (" to select an artboard  |  ", false),
            ("Drag", true),
            (" on the canvas to create one (", false),
            ("Shift", true),
            (" selects several, or draws one inside an artboard)", false),
        ],
        "width" => &[
            ("Drag", true),
            (" a stroke to add a width point  |  ", false),
            ("Alt+Drag", true),
            (" a handle to change one side  |  ", false),
            ("Alt+Shift+Click", true),
            (" to add a width point  |  ", false),
            ("Shift+Click", true),
            (" to select more points  |  ", false),
            ("Double-click", true),
            (" a point to edit it  |  ", false),
            ("Delete", true),
            (" to remove points", false),
        ],
        "puppetWarp" => &[
            ("Click", true),
            (" the art to add a pin  |  ", false),
            ("Shift+Click", true),
            (" to select more pins  |  ", false),
            ("Drag", true),
            (" a pin to warp  |  ", false),
            ("Alt+Drag", true),
            (" near a selected pin to rotate  |  ", false),
            ("Delete", true),
            (" to remove pins", false),
        ],
        "warp" => &[
            ("Drag", true),
            (" across paths to push them along  |  ", false),
            ("Alt+Drag", true),
            (" to size the brush (", false),
            ("Shift", true),
            (" keeps its proportions)", false),
        ],
        "twirl" | "pucker" | "bloat" => &[
            ("Click or drag", true),
            (" over paths, and hold still to keep going  |  ", false),
            ("Alt+Drag", true),
            (" to size the brush (", false),
            ("Shift", true),
            (" keeps its proportions)", false),
        ],
        "scallop" | "crystallize" | "wrinkle" => &[
            ("Click or drag", true),
            (" over paths to roughen their outlines  |  ", false),
            ("Alt+Drag", true),
            (" to size the brush (", false),
            ("Shift", true),
            (" keeps its proportions)", false),
        ],
        "perspectiveSelection" => &[
            ("Drag", true),
            (" to move in perspective  |  ", false),
            ("Alt+Drag", true),
            (" to copy  |  ", false),
            ("5", true),
            (" while dragging to move perpendicular to the plane  |  ", false),
            ("Drag a handle", true),
            (" to scale in perspective", false),
        ],
        "blend" => &[
            ("Click", true),
            (" an object, then another to blend them  |  ", false),
            ("Click an anchor point", true),
            (" to blend from it  |  ", false),
            ("Alt+Click", true),
            (" to set spacing and orientation", false),
        ],
        _ => return None,
    })
}

/// Every hint-bar fragment (the action after the last `+` of a chord included), so the catalog tests
/// can insist a complete language covers them. Keys that no language translates are left out: a
/// digit, a letter, and a modifier on its own ([`lone_modifier`]).
pub fn hint_strings() -> Vec<&'static str> {
    let mut v = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for tool in vectorcraft_tools::catalog::all_tools().map(|t| t.id).chain([
        ANIMATED_ZOOM_HINT,
        REPEATER_HANDLES_HINT,
        REFLECT_AXIS_HINT,
        ROTATE_DRAG_HINT,
        ROTATE_DRAG_BOX_HINT,
        ROTATE_NO_BOX_HINT,
    ]) {
        for &(text, bold) in hint_for(tool).unwrap_or(&[]) {
            let text = if bold { text.rsplit_once('+').map_or(text, |(_, k)| k) } else { text };
            let key = bold && (text.chars().count() == 1 || lone_modifier(text).is_some());
            if !text.is_empty() && !key && seen.insert(text) {
                v.push(text);
            }
        }
    }
    v
}

/// The platform's name of a hint's modifier key written on its own ("Alt", "Cmd"), as the menus write it
/// in a chord; none for any other text.
fn lone_modifier(text: &str) -> Option<String> {
    let chord = match text {
        "Alt" => "Alt+A",
        "Cmd" => "Cmd+A",
        _ => return None,
    };
    let shown = crate::keymap::chord_text(chord);
    Some(shown.strip_suffix('A').map_or(text, |m| m.trim_end_matches('+')).to_string())
}

/// Returns the hint bar's segments for `tool`, with keys named as the menus name them (Alt and Ctrl on
/// Windows and Linux, ⌥ and ⌘ on macOS). Every tool in the catalog, the Zoom tool's animated variant and
/// the Selection tool's variant with a Repeater's handles have a hint of their own. Other identifiers, such as the place cursor, have no tool hint and point to Search Commands.
pub(super) fn hint_segments(app: &VectorcraftApp, tool: &str) -> Vec<(Cow<'static, str>, bool)> {
    if let Some(segments) = hint_for(tool) {
        return shown_segments(segments);
    }
    match menus::shortcut_of(app, "help.commandPalette") {
        Some(chord) => vec![
            (Cow::Borrowed(tl!("Press ")), false),
            (Cow::Owned(chord.display(crate::keymap::platform())), true),
            (Cow::Borrowed(tl!(" to search every command")), false),
        ],
        None => shown_segments(&[(tl!("Use "), false), (tl!("Help › Search Commands…"), true), (tl!(" to search every command"), false)]),
    }
}

/// Returns the hint bar's segments for `tool` as [`hint_segments`] shows them, using the Zoom tool's animated
/// variant when `animated_zoom` is on. Every tool in the catalog has a hint, and so do the two variants: the Zoom
/// tool's animated one and the Selection tool's with a Repeater's handles.
/// Returns `None` for any other identifier, such as the place cursor.
pub(crate) fn tool_hint(tool: &str, animated_zoom: bool) -> Option<Vec<(Cow<'static, str>, bool)>> {
    let tool = if tool == "zoom" && animated_zoom { ANIMATED_ZOOM_HINT } else { tool };
    hint_for(tool).map(shown_segments)
}

/// A hint's key or gesture word. The `key` context keeps a key apart from a command or an object of the same
/// name: `Delete` and `Tab` are keys here, and `Type` is what to do.
fn key_word(text: &'static str) -> &'static str {
    crate::i18n::tr_ctx(crate::i18n::current(), "key", text)
}

fn shown_segments(segments: &[(&'static str, bool)]) -> Vec<(Cow<'static, str>, bool)> {
    segments
        .iter()
        .map(|&(text, bold)| {
            // Key names ("Click", "Esc") translate; in a chord ("Alt+Drag") the modifiers are named for
            // the platform and only the action after the last `+` translates.
            if !bold {
                return (Cow::Borrowed(tl!(text)), bold);
            }
            if let Some(key) = lone_modifier(text) {
                return (Cow::Owned(key), bold);
            }
            match text.rsplit_once('+') {
                Some((_, key)) if !key.is_empty() => {
                    let mut pretty = crate::keymap::chord_text(text);
                    // A click or a drag is no key, so its chord comes back as written.
                    if pretty == text && !crate::keymap::platform().is_mac() {
                        pretty = pretty.replace("Cmd+", "Ctrl+");
                    }
                    if let Some(prefix_len) = pretty.strip_suffix(key).map(str::len) {
                        pretty.truncate(prefix_len);
                        pretty.push_str(key_word(key));
                    }
                    (Cow::Owned(pretty), bold)
                }
                _ => (Cow::Owned(crate::keymap::chord_text(key_word(text))), bold),
            }
        })
        .collect()
}

/// Returns the text the Help Bar shows now and which parts are bold.
pub(crate) fn bar_segments(app: &VectorcraftApp, ctx: &egui::Context) -> Vec<(Cow<'static, str>, bool)> {
    match crate::dialogs::three_d::hint(app) {
        Some(hint) => vec![(Cow::Borrowed(hint), false)],
        None => {
            // While Cmd is held, the hints of the selection tool it lends. A Repeater's handles take no press with
            // Cmd, Ctrl or Alt held, so the Selection tool then keeps its own hint.
            let held = crate::canvas::held_mods_for(app, ctx);
            let tool = app.session.shown_tool_id(&held);
            let modified = held.cmd || held.ctrl || held.alt;
            let box_only = app.session.tool_rotating_box_only();
            let hint = match tool {
                "zoom" if crate::canvas::animated_zoom(&app.session.prefs) => ANIMATED_ZOOM_HINT,
                "selection" if !modified && crate::canvas::repeater_handles_shown(app, tool) => REPEATER_HANDLES_HINT,
                "reflect" if app.session.prefs.reflect_drag_draws_axis => REFLECT_AXIS_HINT,
                "rotate" if box_only == Some(true) => ROTATE_DRAG_BOX_HINT,
                "rotate" if box_only.is_some() => ROTATE_DRAG_HINT,
                "rotate" if app.session.tool_busy() => ROTATE_NO_BOX_HINT,
                _ => tool,
            };
            hint_segments(app, hint)
        }
    }
}

pub(crate) fn hint_version(app: &VectorcraftApp, ctx: &egui::Context) -> Option<u64> {
    Some(crate::dock::inputs::generation(ctx, "help-slot", bar_segments(app, ctx)))
}

/// Shows the hint bar: the help icon and one line of the active tool's hint, bold segments in the strong face.
pub fn hint_bar(app: &mut VectorcraftApp, ui: &mut Ui) {
    let segments = bar_segments(app, ui.ctx());
    let bar = Bar::new(tl!("Help Bar"), BarKind::Status).background_press(BarBackgroundPress::Absorb).show(ui, |ui, _| {
        Icon::new(IconSpec::svg(IconId::new("dc-help"))).size(ControlSize::Md).show(ui);
        let spans = segments
            .iter()
            .map(|(text, bold)| {
                let span = Span::new(text.clone());
                if *bold { span.strong() } else { span }
            })
            .collect();
        Text::styled(spans).elide(Elide::End).show(ui);
    });
    if super::bar_hide_menu(ui, &bar.output.response, tl!("Help Bar"), tl!("Hide Help Bar"), &[]) {
        super::hide_bar(app, "window.helpBar", tl!("Help Bar hidden. You can show it again from the Window menu."));
    }
}
