use super::{
    CLASSIC_EXTRUDE, CLASSIC_REVOLVE, CLASSIC_ROTATE, CROP_MARKS, EXTRUDE, INFLATE, PATHFINDER_EFFECTS, RASTERIZE, REVOLVE, ROTATE, TRAP, Value,
    json, trap,
};

/// Catalogue entry for one effect.
#[derive(Clone, Debug, PartialEq)]
pub struct EffectInfo {
    /// Stable id, e.g. `distort.roughen`.
    pub id: &'static str,
    /// Menu label (with the ellipsis when the effect has a dialog).
    pub label: &'static str,
    /// Effect-menu path, e.g. `["Effect", "Distort & Transform"]`.
    pub menu: &'static [&'static str],
    /// Human/agent-readable parameter documentation.
    pub params: &'static str,
    /// Dialog defaults.
    pub defaults: Value,
    /// Raster (painted) rather than geometry effect.
    pub raster: bool,
    /// The parameters that are distances in points (Scale Strokes & Effects scales them).
    pub lengths: Lengths,
}

/// Which of an effect's parameters are distances in points.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Lengths {
    /// Always distances.
    pub always: &'static [&'static str],
    /// Distances while the effect's `relative` parameter is false (percentages of the object's
    /// size otherwise).
    pub absolute: &'static [&'static str],
}

impl Lengths {
    /// The distance parameters while the effect's `relative` parameter is `relative`.
    pub fn keys(&self, relative: bool) -> impl Iterator<Item = &'static str> + '_ {
        self.always.iter().chain(if relative { &[][..] } else { self.absolute }).copied()
    }
}

/// Is parameter `key` of effect `id` a distance in points while its `relative` parameter is
/// `relative`?
pub fn is_length(id: &str, key: &str, relative: bool) -> bool {
    catalog_index().get(id).is_some_and(|info| info.lengths.keys(relative).any(|k| k == key))
}

/// The range in points that distance parameter `key` of effect `id` is kept within, as its
/// parameter documentation gives it (`{edgeWidth: pt 1..14 (2), …}`); `None` when it gives none.
pub fn length_range(id: &str, key: &str) -> Option<std::ops::RangeInclusive<f64>> {
    documented_range(id, key, "pt")
}

/// The range of parameter `key` of effect `id` when it is a size in pixels of the Document Raster
/// Effects resolution (`{maxRadius: px 4..127 (8), …}`), which no unit setting changes and which
/// stays in pixels when the resolution does; `None` for other parameters.
pub fn raster_px_range(id: &str, key: &str) -> Option<std::ops::RangeInclusive<f64>> {
    documented_range(id, key, "px")
}

/// The range of parameter `key` of effect `id` when it is a difference between color levels
/// (`{threshold: levels 0.1..100 (25; …), …}`); `None` for other parameters.
pub fn level_range(id: &str, key: &str) -> Option<std::ops::RangeInclusive<f64>> {
    documented_range(id, key, "levels")
}

/// The range of number parameter `key` of effect `id` when its parameter documentation gives one with no unit
/// (`{amount: 1..100 (10; …), …}`); `None` otherwise.
pub fn number_range(id: &str, key: &str) -> Option<std::ops::RangeInclusive<f64>> {
    documented_range(id, key, "")
}

/// The range an effect with a texture surface draws parameter `key` within: `scaling`, a percentage of the texture's
/// size, or `relief`, its depth. An effect takes a number outside it and draws the nearer end. `None` for other
/// parameters, and for the `relief` of an effect without a texture (Note Paper, Patchwork).
pub fn texture_surface_range(id: &str, key: &str) -> Option<std::ops::RangeInclusive<f64>> {
    if !matches!(key, "scaling" | "relief") {
        return None;
    }
    let textured = catalog_index().get(id)?.defaults.get("texture").is_some_and(serde_json::Value::is_string);
    textured.then(|| any_documented_range(id, key)).flatten()
}

/// The range parameter `key` of effect `id` is documented with, after any number of unit words
/// (`key: lo..hi`, `key: unit lo..hi`, `key: screen angle deg lo..hi`) or as the first word of its
/// description in parentheses (`key: unit (lo..hi, default)`), and before the rest of that
/// description or the next parameter; `None` when its documentation gives none.
pub(crate) fn any_documented_range(id: &str, key: &str) -> Option<std::ops::RangeInclusive<f64>> {
    let doc = catalog_index().get(id)?.params;
    let starts = |at: usize| starts_key(doc, at);
    doc.match_indices(key).map(|(at, _)| at).filter(|at| starts(*at)).find_map(|at| {
        let rest = doc.get(at + key.len()..)?;
        let rest = rest.strip_prefix(": ").or_else(|| rest.strip_prefix("?: "))?;
        for word in rest.split_whitespace() {
            let opens = word.starts_with('(');
            if let Some((lo, hi)) = word.trim_start_matches('(').split_once("..") {
                let (lo, hi) = (lo.parse::<f64>().ok()?, hi.trim_end_matches([',', ';', ')', '}']).parse::<f64>().ok()?);
                return (lo.is_finite() && hi.is_finite() && lo <= hi).then_some(lo..=hi);
            }
            if opens {
                return None;
            }
            if word.ends_with([',', '}']) {
                return None;
            }
        }
        None
    })
}

/// The range a command takes a number for parameter `key` of effect `id` from: the documented one
/// ([`any_documented_range`]), widened to the size that scaling the object with its effects reached in `params`
/// ([`crate::drawn_length_range`]). `None` for a parameter documented without a range, for the scaling and relief of a
/// texture surface ([`texture_surface_range`]), and for the 3D effects, whose values [`crate::validate_three_d`]
/// checks together.
pub fn taken_range(id: &str, key: &str, params: &serde_json::Value) -> Option<std::ops::RangeInclusive<f64>> {
    if crate::is_three_d(id) || texture_surface_range(id, key).is_some() {
        return None;
    }
    let documented = any_documented_range(id, key)?;
    Some(match crate::drawn_length_range(id, key, params) {
        Some(drawn) => documented.start().min(*drawn.start())..=documented.end().max(*drawn.end()),
        None => documented,
    })
}

/// The choices parameter `key` of effect `id` is documented with (`key: "a"|"b"`, a note in
/// parentheses allowed after a choice: `key: "a" (note)|"b"`); `None` when its documentation gives
/// fewer than two.
pub(crate) fn documented_choices(id: &str, key: &str) -> Option<Vec<&'static str>> {
    let doc = catalog_index().get(id)?.params;
    doc.match_indices(key).map(|(at, _)| at).filter(|at| starts_key(doc, *at)).find_map(|at| {
        let rest = doc.get(at + key.len()..)?;
        let mut rest = rest.strip_prefix(": ").or_else(|| rest.strip_prefix("?: "))?;
        let mut choices = vec![];
        while let Some((choice, after)) = rest.strip_prefix('"').and_then(|r| r.split_once('"')) {
            choices.push(choice);
            let after = match after.strip_prefix(" (") {
                Some(note) => note.get(note.find(')')? + 1..)?,
                None => after,
            };
            match after.strip_prefix('|') {
                Some(next) => rest = next,
                None => break,
            }
        }
        (choices.len() >= 2).then_some(choices)
    })
}

/// The range parameter `key` of effect `id` is documented with in `unit` (`key: unit lo..hi`), or with no unit
/// (`key: lo..hi`) when `unit` is empty.
fn documented_range(id: &str, key: &str, unit: &str) -> Option<std::ops::RangeInclusive<f64>> {
    let doc = catalog_index().get(id)?.params;
    let starts = |at: usize| starts_key(doc, at);
    let rest = doc.match_indices(key).map(|(at, _)| at).filter(|at| starts(*at)).find_map(|at| {
        let rest = doc.get(at + key.len()..)?;
        let rest = rest.strip_prefix(": ").or_else(|| rest.strip_prefix("?: "))?;
        if unit.is_empty() { Some(rest) } else { rest.strip_prefix(unit)?.strip_prefix(' ') }
    })?;
    let (lo, hi) = rest.split_whitespace().next()?.split_once("..")?;
    let (lo, hi) = (lo.parse::<f64>().ok()?, hi.trim_end_matches(',').parse::<f64>().ok()?);
    (lo.is_finite() && hi.is_finite() && lo <= hi).then_some(lo..=hi)
}

/// Can a parameter name start at byte `at` of parameter documentation `doc`: after `{`, a space or
/// a comma?
fn starts_key(doc: &str, at: usize) -> bool {
    doc.get(..at).and_then(|s| s.chars().last()).is_some_and(|c| matches!(c, '{' | ' ' | ','))
}

/// The distance parameters of effect `id` (none for unknown effects).
fn lengths_of(id: &str) -> Lengths {
    let always = |always| Lengths { always, absolute: &[] };
    match id {
        "convertToShape.rectangle" | "convertToShape.ellipse" => always(&["extraW", "extraH", "width", "height"]),
        "convertToShape.roundedRectangle" => always(&["extraW", "extraH", "width", "height", "radius"]),
        "distort.roughen" | "distort.zigZag" => Lengths { always: &[], absolute: &["size"] },
        "distort.tweak" => Lengths { always: &[], absolute: &["h", "v"] },
        "distort.transform" => always(&["moveH", "moveV"]),
        "path.offsetPath" => always(&["offset"]),
        "threeD.revolve" => always(&["offset"]),
        "threeD.extrude" => always(&["depth", "bevelWidth", "bevelHeight"]),
        "threeD.classicExtrude" => always(&["depth", "bevelHeight"]),
        "threeD.classicRevolve" => always(&["offset"]),
        "threeD.inflate" => always(&["depth"]),
        "path.outlineStroke" => always(&["width"]),
        "stylize.roundCorners" | "stylize.feather" | "blur.gaussian" | "blur.smart" | "sharpen.unsharpMask" => always(&["radius"]),
        "stylize.vectorBevel" => always(&["size"]),
        "stylize.scribble" => always(&["overlap", "overlapVariation", "strokeWidth", "spacing", "spacingVariation"]),
        "stylize.dropShadow" => always(&["x", "y", "blur"]),
        "stylize.innerGlow" | "stylize.outerGlow" => always(&["blur"]),
        "stylize.glowingEdges" => always(&["edgeWidth", "smoothness"]),
        "brushStrokes.accentedEdges" => always(&["edgeWidth"]),
        "artistic.paletteKnife" => always(&["strokeSize"]),
        "artistic.coloredPencil" => always(&["pencilWidth"]),
        "artistic.paintDaubs" => always(&["brushSize"]),
        "brushStrokes.angledStrokes" | "brushStrokes.crosshatch" | "brushStrokes.inkOutlines" => always(&["strokeLength"]),
        "brushStrokes.spatter" => always(&["sprayRadius"]),
        "brushStrokes.sprayedStrokes" => always(&["strokeLength", "sprayRadius"]),
        "brushStrokes.sumiE" => always(&["strokeWidth"]),
        "pixelate.crystallize" | "pixelate.pointillize" => always(&["cellSize"]),
        "texture.craquelure" => always(&["crackSpacing"]),
        "texture.mosaicTiles" => always(&["tileSize", "groutWidth"]),
        "texture.patchwork" => always(&["squareSize"]),
        "texture.stainedGlass" => always(&["cellSize"]),
        "sketch.waterPaper" => always(&["fiberLength"]),
        TRAP => always(&["thickness", "precision"]),
        // The Pathfinder Options' refit tolerance.
        id if crate::takes_pathfinder_options(id) => always(&["precision"]),
        RASTERIZE => always(&["addAround"]),
        // The points one unit of the filter measures.
        crate::SVG_FILTER => always(&["scale"]),
        _ => Lengths::default(),
    }
}

const WARP_DOC: &str = "{bend: % (-100..100, 50; with a bend or a distortion, placed gradients move and scale from the object's bounds to its warped bounds, and images bend as 10 × 10 cells of two triangles unless the pieces would make the art pass 2,000,000 objects or the image's frame keeps its shape past the anchor budget), horizontal: % distortion (-100..100, 0), vertical: % distortion (-100..100, 0), orientation: \"horizontal\"|\"vertical\", version: 0|1 (the map: 1 bends each style as one Bézier patch over the bounds, which new and imported warps get; 0, or none, is VectorCraft's earlier map, which warps saved without a version keep), strokeBounds: bool (false; true: the bounds of a path or compound path take in its strokes, as in stroked paths whose warp .ai import reads that way)}";

const DT: &[&str] = &["Effect", "Distort & Transform"];

const PATH: &[&str] = &["Effect", "Path"];

const SHAPE: &[&str] = &["Effect", "Convert to Shape"];

const STYLIZE: &[&str] = &["Effect", "Stylize"];

const WARP: &[&str] = &["Effect", "Warp"];

const BLUR: &[&str] = &["Effect", "Blur"];

const ARTISTIC: &[&str] = &["Effect", "Artistic"];

const BRUSH_STROKES: &[&str] = &["Effect", "Brush Strokes"];

const DISTORT: &[&str] = &["Effect", "Distort"];

const SHARPEN: &[&str] = &["Effect", "Sharpen"];

const SKETCH: &[&str] = &["Effect", "Sketch"];

const PIXELATE: &[&str] = &["Effect", "Pixelate"];

const TEXTURE: &[&str] = &["Effect", "Texture"];

const VIDEO: &[&str] = &["Effect", "Video"];

const PATHFINDER: &[&str] = &["Effect", "Pathfinder"];

const PLUGINS: &[&str] = &["Effect", "Plug-ins"];

const ADJUST: &[&str] = &["Effect", "Color Adjustments"];

/// The warp styles in Illustrator's Style menu order: (id suffix, label).
pub const WARP_STYLES: [(&str, &str); 15] = [
    ("arc", "Arc…"),
    ("arcLower", "Arc Lower…"),
    ("arcUpper", "Arc Upper…"),
    ("arch", "Arch…"),
    ("bulge", "Bulge…"),
    ("shellLower", "Shell Lower…"),
    ("shellUpper", "Shell Upper…"),
    ("flag", "Flag…"),
    ("wave", "Wave…"),
    ("fish", "Fish…"),
    ("rise", "Rise…"),
    ("fisheye", "Fisheye…"),
    ("inflate", "Inflate…"),
    ("squeeze", "Squeeze…"),
    ("twist", "Twist…"),
];

/// Every supported effect with its dialog defaults.
pub fn effect_catalog() -> Vec<EffectInfo> {
    let g = |id, label, menu, params, defaults| EffectInfo { id, label, menu, params, defaults, raster: false, lengths: lengths_of(id) };
    let r = |id, label, menu, params, defaults| EffectInfo { id, label, menu, params, defaults, raster: true, lengths: lengths_of(id) };
    let mut v = vec![
        g(
            REVOLVE,
            "Revolve…",
            &["Effect", "3D and Materials"],
            "{angle: degrees (0..360, 360), offset: pt (0..100000, 0), edge: left|right, rotationX: degrees (0), rotationY: degrees (0), rotationZ: degrees (0), perspectiveAngle: degrees (0..160, 0; 0 is none, wider brings the eye nearer), perspective: % (0..100; the earlier form, read as the perspectiveAngle that shows the same view), segments: integer (8..128, 64), shade: bool (true), lightColor: #rrggbb (white, #ffffff; legacy directional light color), lights: null or array of 1..10 objects (color: #rrggbb, intensity: % 0..100, rotation: degrees -180..180, height: degrees 0..90, softness: % 0..100, behind: bool; overrides the single-light fields; ambient is shared), lightRotation: degrees (-180..180, 125.26; round the object on the page, 0 on its right, counterclockwise), lightHeight: degrees (0..90, 30; 0 beside the object, 90 straight in front), lightBehind: bool (false; true lights it from behind), lightIntensity: % (0..100, 80), lightSoftness: % (0..100, 0; how far round the object the light reaches, and how much it blurs the shadow), ambient: % (0..200, 25; Ambient Light), environment: studio|studioSoft|studioContrast|overcast|sunset|warehouse|night (studio; the surroundings the surface reflects, scaled by ambient; with the three environment settings at their defaults only a material other than the default reflects the studio, and a rendered image draws studio as even ambient light without reflections), environmentRotation: degrees (-180..180, 0; about the page's vertical axis, counterclockwise seen from above), environmentIntensity: % (0..200, 100; scales the reflections and leaves the ambient light on the paint), lightAzimuth: degrees (the earlier form: with lightElevation, read as the lightRotation, lightHeight and lightBehind of the same light), lightElevation: degrees (the earlier form, with lightAzimuth), shadow: bool (false; in the shaded faces the first light casts a shadow, black at 50% times the art's opacity, hard-edged at the first light's softness 0 and blurred above it; with render mode rendered, every light with an intensity above 0 casts shadows in the image), shadowPosition: behind|below (behind; behind: on a plane square to the view, below: on the floor under the object, turned with it), shadowDistance: % (0..100, 0; how far the plane is from the object, as a share of its largest size), shadowBounds: % (10..400, 100; how far the plane reaches: at 100 it is four times the object's largest size across), cap: bool (true: solid, closing circular ends of open profiles and a partial sweep's cut sides; false: hollow), expandVisibleOnly: bool (true, trim covered opaque solid surfaces only on Expand Appearance; surfaces with graphics keep every face), graphics: array of 0..64 objects ([]; the 3D and Materials panel's Graphics on the swept side, see threeD.mapGraphic: symbol: name of a document symbol, face: front (the side), x: pt (0; the offset of the graphic's center from the middle of the side, around the axis: the angle times the profile's distance from the axis at that point), y: pt (0; along the profile, toward its lower end), scale: % (1..10000, 100), rotation: degrees (-360..360, 0; counterclockwise); wrapped around the side at its own size, so it reaches farther around where the profile comes nearer the axis, shaded with it and drawn only where the side's outside faces the viewer; a full turn cuts it at the back; nothing on the caps), material: object ({roughness: 1, metallic: 0}; the 3D and Materials panel's Materials › Properties: roughness: 0..1 (1; lower values give a smaller, brighter highlight), metallic: 0..1 (0; higher values tint the reflected light with the paint and darken the diffuse light); a key left out keeps its default, and any other key or value is an error; the default draws as before), render: object ({mode: shaded}; mode: shaded|wireframe|rendered, wireframe draws the edges of the faces the effect draws, each once, stroked 0.5 pt black with round joins, with no fill, shadow or graphics, whatever the opacity of the fills, strokes and group members, while the effect stays live; the stroke is VectorCraft's own; rendered draws the solid as one image with a depth buffer, lit by every light; with shadow on, every light with an intensity above 0 casts shadows on the solid and on the shadow plane in the image, and with it off none does; it draws the shaded faces when the image can't be made, for a gradient, pattern or graphics, or when a later geometry effect reshapes paths but leaves images unchanged; a solid below 100% opacity or in a blending mode other than Normal draws its own image in that opacity and blending mode (Revolve on a group draws the shaded faces instead); quality: low|medium|high (medium; 1, 2 x 2 or 3 x 3 samples a pixel, VectorCraft's own), resolution: null or ppi 1..2400 (null: Document Raster Effects Settings), background: transparent|white (transparent), colorModel: document|grayscale|bitmap (document: RGB pixels in every document, which a CMYK document's PDF export converts as it converts raster effect images; grayscale: the Rec. 709 luma of each pixel; bitmap: two pixel values, black and white with background white, or black and transparent with background transparent, where a dark pixel at least half covered is black; applied after the background; grayscale and bitmap images are stored as 8-bit gray PNGs, with alpha unless every pixel is opaque); any other key or value is an error)}. Shaded surfaces use smooth vector gradients automatically; intersecting profiles use approximate painter visibility.",
            json!({"angle":360.0,"offset":0.0,"edge":"left","rotationX":0.0,"rotationY":0.0,"rotationZ":0.0,"perspectiveAngle":0.0,"segments":64,"shade":true,"lightColor":"#ffffff","lights":null,"lightRotation":125.26438968275465,"lightHeight":30.0,"lightBehind":false,"lightIntensity":80.0,"lightSoftness":0.0,"ambient":25.0,"environment":"studio","environmentRotation":0.0,"environmentIntensity":100.0,"shadow":false,"shadowPosition":"behind","shadowDistance":0.0,"shadowBounds":100.0,"cap":true,"expandVisibleOnly":true,"graphics":[],"material":{"roughness":1.0,"metallic":0.0},"render":{"mode":"shaded"}}),
        ),
        g(
            EXTRUDE,
            "Extrude & Bevel…",
            &["Effect", "3D and Materials"],
            "{depth: pt (0..2000, 50), twist: degrees (0..360, 0; the back turned against the front), taper: % (1..100, 100; the back's size), cap: bool (true: solid; false: hollow), bevel: none|classic|rounded|cove|step|ogee (none; or custom, a bevel of the user's own drawn by bevelProfile), bevelWidth: pt (0..1000, 4), bevelHeight: pt (0..1000, 4), bevelRepeat: integer (1..32, 1), bevelSpace: % (0..90, 0; flat between repeats), bevelInside: bool (false: added around the shape; true: carved into it), bevelBothSides: bool (false), bevelName: string (a custom bevel's name), bevelProfile: [[x, y], …] (a custom bevel's 2 to 64 points, shares 0..1 of the width and height from [0, 0] at the cap's edge to [1, 1] at the side wall, joined by straight lines; effect.apply and effect.setParams also take bevel {custom: name}, a bevel of the bevels file (threeD.bevels.list), and store it as bevel custom with its bevelName and bevelProfile), rotationX: degrees (-180..180, -21.88), rotationY: degrees (-180..180, -23.4), rotationZ: degrees (-180..180, 9.06; the defaults are the Off-Axis Front position), perspectiveAngle: degrees (0..160, 0; 0 is none, wider brings the eye nearer), perspective: % (0..100; the earlier form, read as the perspectiveAngle that shows the same view), shade: bool (true), lightColor: #rrggbb (white, #ffffff; legacy directional light color), lights: null or array of 1..10 objects (color: #rrggbb, intensity: % 0..100, rotation: degrees -180..180, height: degrees 0..90, softness: % 0..100, behind: bool; overrides the single-light fields; ambient is shared), lightRotation: degrees (-180..180, 125.26; round the object on the page, 0 on its right, counterclockwise), lightHeight: degrees (0..90, 30; 0 beside the object, 90 straight in front), lightBehind: bool (false; true lights it from behind), lightIntensity: % (0..100, 80), lightSoftness: % (0..100, 0; how far round the object the light reaches, and how much it blurs the shadow), ambient: % (0..200, 25; Ambient Light), environment: studio|studioSoft|studioContrast|overcast|sunset|warehouse|night (studio; the surroundings the surface reflects, scaled by ambient; with the three environment settings at their defaults only a material other than the default reflects the studio, and a rendered image draws studio as even ambient light without reflections), environmentRotation: degrees (-180..180, 0; about the page's vertical axis, counterclockwise seen from above), environmentIntensity: % (0..200, 100; scales the reflections and leaves the ambient light on the paint), lightAzimuth: degrees (the earlier form: with lightElevation, read as the lightRotation, lightHeight and lightBehind of the same light), lightElevation: degrees (the earlier form, with lightAzimuth), shadow: bool (false; in the shaded faces the first light casts a shadow, black at 50% times the art's opacity, hard-edged at the first light's softness 0 and blurred above it; with render mode rendered, every light with an intensity above 0 casts shadows in the image), shadowPosition: behind|below (behind; behind: on a plane square to the view, below: on the floor under the object, turned with it), shadowDistance: % (0..100, 0; how far the plane is from the object, as a share of its largest size), shadowBounds: % (10..400, 100; how far the plane reaches: at 100 it is four times the object's largest size across), graphics: array of 0..64 objects ([]; the 3D and Materials panel's Graphics on the caps and the side, see threeD.mapGraphic: symbol: name of a document symbol, face: front|back|side (front; the back reads left to right as seen from behind; side is the walls and bevels), x: pt (0; the offset of the graphic's center from the center of the object's bounds, in the face's own plane; on the side from the middle of the side unrolled flat, along the outline, clockwise from its top), y: pt (0; on the side from the front toward the back), scale: % (1..10000, 100; of the symbol's own size), rotation: degrees (-360..360, 0; counterclockwise); drawn turned, foreshortened and shaded with the face and clipped to it: on a cap of a solid object only, and on the side of a solid or hollow object wrapped around it and drawn only where its outside faces the viewer), material: object ({roughness: 1, metallic: 0}; as Revolve's), render: object ({mode: shaded}; mode: shaded|wireframe|rendered, quality, resolution, background and colorModel, as Revolve's)}. The front face is the art, extruded backwards about the centre of its bounds; painted with the top fill (else the top stroke).",
            json!({"depth":50.0,"twist":0.0,"taper":100.0,"cap":true,"bevel":"none","bevelWidth":4.0,"bevelHeight":4.0,"bevelRepeat":1,"bevelSpace":0.0,"bevelInside":false,"bevelBothSides":false,"rotationX":-21.88,"rotationY":-23.4,"rotationZ":9.06,"perspectiveAngle":0.0,"shade":true,"lightColor":"#ffffff","lights":null,"lightRotation":125.26438968275465,"lightHeight":30.0,"lightBehind":false,"lightIntensity":80.0,"lightSoftness":0.0,"ambient":25.0,"environment":"studio","environmentRotation":0.0,"environmentIntensity":100.0,"shadow":false,"shadowPosition":"behind","shadowDistance":0.0,"shadowBounds":100.0,"graphics":[],"material":{"roughness":1.0,"metallic":0.0},"render":{"mode":"shaded"}}),
        ),
        g(
            INFLATE,
            "Inflate…",
            &["Effect", "3D and Materials"],
            "{depth: pt (0..2000, 0; flat depth between front and back), twist: degrees (0..360, 0; the back turned against the front), taper: % (1..100, 100; the back's size), cap: bool (true: solid; false: no back, a shell open behind), volume: % (0..100, 50; 50 rounds the edge like a half sphere), bothSides: bool (false: flat back), rotationX: degrees (-180..180, -21.88), rotationY: degrees (-180..180, -23.4), rotationZ: degrees (-180..180, 9.06; the defaults are the Off-Axis Front position), perspectiveAngle: degrees (0..160, 0; 0 is none, wider brings the eye nearer), perspective: % (0..100; the earlier form, read as the perspectiveAngle that shows the same view), shade: bool (true), lightColor: #rrggbb (white, #ffffff; legacy directional light color), lights: null or array of 1..10 objects (color: #rrggbb, intensity: % 0..100, rotation: degrees -180..180, height: degrees 0..90, softness: % 0..100, behind: bool; overrides the single-light fields; ambient is shared), lightRotation: degrees (-180..180, 125.26; round the object on the page, 0 on its right, counterclockwise), lightHeight: degrees (0..90, 30; 0 beside the object, 90 straight in front), lightBehind: bool (false; true lights it from behind), lightIntensity: % (0..100, 80), lightSoftness: % (0..100, 0; how far round the object the light reaches, and how much it blurs the shadow), ambient: % (0..200, 25; Ambient Light), environment: studio|studioSoft|studioContrast|overcast|sunset|warehouse|night (studio; the surroundings the surface reflects, scaled by ambient; with the three environment settings at their defaults only a material other than the default reflects the studio, and a rendered image draws studio as even ambient light without reflections), environmentRotation: degrees (-180..180, 0; about the page's vertical axis, counterclockwise seen from above), environmentIntensity: % (0..200, 100; scales the reflections and leaves the ambient light on the paint), lightAzimuth: degrees (the earlier form: with lightElevation, read as the lightRotation, lightHeight and lightBehind of the same light), lightElevation: degrees (the earlier form, with lightAzimuth), shadow: bool (false; in the shaded faces the first light casts a shadow, black at 50% times the art's opacity, hard-edged at the first light's softness 0 and blurred above it; with render mode rendered, every light with an intensity above 0 casts shadows in the image), shadowPosition: behind|below (behind; behind: on a plane square to the view, below: on the floor under the object, turned with it), shadowDistance: % (0..100, 0; how far the plane is from the object, as a share of its largest size), shadowBounds: % (10..400, 100; how far the plane reaches: at 100 it is four times the object's largest size across), graphics: array of 0..64 objects ([]; the 3D and Materials panel's Graphics on the puffed front and back, see threeD.mapGraphic: symbol: name of a document symbol, face: front|back (front; the back reads left to right as seen from behind and takes graphics with bothSides and cap on), x: pt (0; the offset of the graphic's center from the center of the object's bounds, in the art's plane), y: pt (0), scale: % (1..10000, 100; of the symbol's own size), rotation: degrees (-360..360, 0; counterclockwise); carried straight out from the art's plane onto the puffed face, twist and taper turning and shrinking the back's with it, shaded with the surface and drawn only where its outside faces the viewer), material: object ({roughness: 1, metallic: 0}; as Revolve's), render: object ({mode: shaded}; mode: shaded|wireframe|rendered, quality, resolution, background and colorModel, as Revolve's)}. Painted with the top fill (else the top stroke).",
            json!({"depth":0.0,"twist":0.0,"taper":100.0,"cap":true,"volume":50.0,"bothSides":false,"rotationX":-21.88,"rotationY":-23.4,"rotationZ":9.06,"perspectiveAngle":0.0,"shade":true,"lightColor":"#ffffff","lights":null,"lightRotation":125.26438968275465,"lightHeight":30.0,"lightBehind":false,"lightIntensity":80.0,"lightSoftness":0.0,"ambient":25.0,"environment":"studio","environmentRotation":0.0,"environmentIntensity":100.0,"shadow":false,"shadowPosition":"behind","shadowDistance":0.0,"shadowBounds":100.0,"graphics":[],"material":{"roughness":1.0,"metallic":0.0},"render":{"mode":"shaded"}}),
        ),
        g(
            ROTATE,
            "Rotate…",
            &["Effect", "3D and Materials"],
            "{rotationX: degrees (-180..180, -21.88), rotationY: degrees (-180..180, -23.4), rotationZ: degrees (-180..180, 9.06; the defaults are the Off-Axis Front position), perspectiveAngle: degrees (0..160, 0; 0 is none, wider brings the eye nearer), perspective: % (0..100; the earlier form, read as the perspectiveAngle that shows the same view), shade: bool (true), lightColor: #rrggbb (white, #ffffff; legacy directional light color), lights: null or array of 1..10 objects (color: #rrggbb, intensity: % 0..100, rotation: degrees -180..180, height: degrees 0..90, softness: % 0..100, behind: bool; overrides the single-light fields; ambient is shared), lightRotation: degrees (-180..180, 125.26; round the object on the page, 0 on its right, counterclockwise), lightHeight: degrees (0..90, 30; 0 beside the object, 90 straight in front), lightBehind: bool (false; true lights it from behind), lightIntensity: % (0..100, 80), lightSoftness: % (0..100, 0; how far round the object the light reaches, and how much it blurs the shadow), ambient: % (0..200, 25; Ambient Light), environment: studio|studioSoft|studioContrast|overcast|sunset|warehouse|night (studio; the surroundings the surface reflects, scaled by ambient; with the three environment settings at their defaults only a material other than the default reflects the studio, and a rendered image draws studio as even ambient light without reflections), environmentRotation: degrees (-180..180, 0; about the page's vertical axis, counterclockwise seen from above), environmentIntensity: % (0..200, 100; scales the reflections and leaves the ambient light on the paint), lightAzimuth: degrees (the earlier form: with lightElevation, read as the lightRotation, lightHeight and lightBehind of the same light), lightElevation: degrees (the earlier form, with lightAzimuth), shadow: bool (false; in the shaded faces the first light casts a shadow, black at 50% times the art's opacity, hard-edged at the first light's softness 0 and blurred above it; with render mode rendered, every light with an intensity above 0 casts shadows in the image), shadowPosition: behind|below (behind; behind: on a plane square to the view, below: on the floor under the object, turned with it), shadowDistance: % (0..100, 0; how far the plane is from the object, as a share of its largest size), shadowBounds: % (10..400, 100; how far the plane reaches: at 100 it is four times the object's largest size across), graphics: array of 0..64 objects ([]; the 3D and Materials panel's Graphics on the plane, as Extrude & Bevel's, with face front only), material: object ({roughness: 1, metallic: 0}; as Revolve's), render: object ({mode: shaded}; mode: shaded|wireframe|rendered, quality, resolution, background and colorModel, as Revolve's; rendered mode checks the paint of every fill and stroke)}. Turns the flat art in 3D about the centre of its bounds; every fill and stroke keeps its paint, shaded as one plane.",
            json!({"rotationX":-21.88,"rotationY":-23.4,"rotationZ":9.06,"perspectiveAngle":0.0,"shade":true,"lightColor":"#ffffff","lights":null,"lightRotation":125.26438968275465,"lightHeight":30.0,"lightBehind":false,"lightIntensity":80.0,"lightSoftness":0.0,"ambient":25.0,"environment":"studio","environmentRotation":0.0,"environmentIntensity":100.0,"shadow":false,"shadowPosition":"behind","shadowDistance":0.0,"shadowBounds":100.0,"graphics":[],"material":{"roughness":1.0,"metallic":0.0},"render":{"mode":"shaded"}}),
        ),
        g(
            CLASSIC_EXTRUDE,
            "Extrude & Bevel (Classic)…",
            &["Effect", "3D and Materials", "3D (Classic)"],
            "{depth: pt (0..2000, 50), cap: bool (true: solid; false: hollow), bevel: none|classic|rounded|cove|step|ogee (none; or custom, a bevel of the user's own drawn by bevelProfile), bevelHeight: pt (1..100, 4; the bevel is as wide as it is tall), bevelInside: bool (false: added around the shape; true: carved into it), bevelName: string (a custom bevel's name), bevelProfile: [[x, y], …] (a custom bevel's points, as for threeD.extrude; bevel {custom: name} takes a bevel of the bevels file), rotationX: degrees (-180..180, -21.88), rotationY: degrees (-180..180, -23.4), rotationZ: degrees (-180..180, 9.06; the defaults are the Off-Axis Front position), perspectiveAngle: degrees (0..160, 0; 0 is none, wider brings the eye nearer), surface: wireframe|none|diffuse|plastic (plastic; wireframe draws the edges of every face, hidden ones included, and fills none; none keeps the paint unlit; diffuse lights the faces softly; plastic adds a glossy highlight), lights: null or array of 1..10 objects (intensity: % 0..100, rotation: degrees -180..180, height: degrees 0..90, behind: bool; overrides the single-light fields; the lights add up; color and softness are not used), lightRotation: degrees (-180..180, 125.26; round the object on the page, 0 on its right, counterclockwise), lightHeight: degrees (0..90, 30; 0 beside the object, 90 straight in front), lightBehind: bool (false; true lights it from behind), lightIntensity: % (0..100, 100), ambient: % (0..100, 50; Ambient Light, every face whichever way it faces), highlightIntensity: % (0..100, 60; plastic only), highlightSize: % (0..100, 90; 100 broad, 0 a small spot; plastic only), blendSteps: integer (1..256, 25; how many levels the shading and the highlight are rounded to), shadingColor: black|custom|none|blackOverprint (black; the color the faces darken toward; none keeps the paint and adds only the highlight; blackOverprint keeps the paint and draws the shading over it as overprinting black, on the black plate, with no highlight), shadingCustom: #rrggbb (#000000; the color shadingColor custom darkens toward), preserveSpotColors: bool (false; a color linked to a spot or global swatch stays a tint of that swatch, lighter where the highlight is, with black multiplied and overprinting where the faces darken, so a spot color keeps its plate; it does nothing while shadingColor is custom, and with blackOverprint every face keeps its paint and swatch link whether it is on or off), drawHiddenFaces: bool (false; also draws the faces turned away, behind the others), mapArt: array of 0..64 objects ([]; Map Art, see threeD.mapArt: surface: integer (1..100000; the numbered surface, one map for a surface), symbol: name of a document symbol, x: pt (-1000000..1000000, 0; the offset of the art's center from the center of the surface laid out flat), y: pt (-1000000..1000000, 0), scaleX: % (1..10000, 100; of the symbol's own width), scaleY: % (1..10000, 100), rotation: degrees (-360..360, 0; counterclockwise); the surfaces are numbered through the object's solids in the order they are built: each solid's front cap and back cap (none on a hollow solid, cap false), then each side wall from corner to corner of the outline, then the bevel above each wall; a map past the object's surfaces draws nothing; wireframe draws no mapped art), mapShade: bool (false; Shade Artwork: the mapped art takes the tone and highlight of its face), mapInvisible: bool (false; Invisible Geometry: with at least one map, only the mapped art is drawn)}. The front face is the art, extruded backwards about the center of its bounds; a solid is built for the top fill and for each stroke, each in its own paint. The defaults, the surface numbering and the limits are VectorCraft's own.",
            json!({"depth":50.0,"cap":true,"bevel":"none","bevelHeight":4.0,"bevelInside":false,"rotationX":-21.88,"rotationY":-23.4,"rotationZ":9.06,"perspectiveAngle":0.0,"surface":"plastic","lights":null,"lightRotation":125.26438968275465,"lightHeight":30.0,"lightBehind":false,"lightIntensity":100.0,"ambient":50.0,"highlightIntensity":60.0,"highlightSize":90.0,"blendSteps":25,"shadingColor":"black","shadingCustom":"#000000","preserveSpotColors":false,"drawHiddenFaces":false,"mapArt":[],"mapShade":false,"mapInvisible":false}),
        ),
        g(
            CLASSIC_REVOLVE,
            "Revolve (Classic)…",
            &["Effect", "3D and Materials", "3D (Classic)"],
            "{angle: degrees (0..360, 360; how far the profile sweeps round the axis), cap: bool (true: solid, the open ends and a partial sweep's cut sides closed; false: hollow), offset: pt (0..1000, 0; the axis's distance from the profile, a ring past 0), edge: left|right (left; the axis is at the left or the right edge of the profile's bounds), rotationX: degrees (-180..180, -21.88), rotationY: degrees (-180..180, -23.4), rotationZ: degrees (-180..180, 9.06; the defaults are the Off-Axis Front position), perspectiveAngle: degrees (0..160, 0; 0 is none, wider brings the eye nearer), surface: wireframe|none|diffuse|plastic (plastic; wireframe draws the edges of every face and fills none; none keeps the paint unlit; diffuse lights the faces softly; plastic adds a glossy highlight), lights: null or array of 1..10 objects (intensity: % 0..100, rotation: degrees -180..180, height: degrees 0..90, behind: bool; overrides the single-light fields; the lights add up; color and softness are not used), lightRotation: degrees (-180..180, 125.26; round the object on the page, 0 on its right, counterclockwise), lightHeight: degrees (0..90, 30; 0 beside the object, 90 straight in front), lightBehind: bool (false; true lights it from behind), lightIntensity: % (0..100, 100), ambient: % (0..100, 50; Ambient Light, every face whichever way it faces), highlightIntensity: % (0..100, 60; plastic only), highlightSize: % (0..100, 90; 100 broad, 0 a small spot; plastic only), blendSteps: integer (1..256, 25; how many levels the shading and the highlight are rounded to), shadingColor: black|custom|none|blackOverprint (black; the color the faces darken toward; none keeps the paint and adds only the highlight; blackOverprint keeps the paint and draws the shading over it as overprinting black, on the black plate, with no highlight), shadingCustom: #rrggbb (#000000; the color shadingColor custom darkens toward), preserveSpotColors: bool (false; a color linked to a spot or global swatch stays a tint of that swatch, lighter where the highlight is, with black multiplied and overprinting where the faces darken, so a spot color keeps its plate; it does nothing while shadingColor is custom, and with blackOverprint every face keeps its paint and swatch link whether it is on or off), mapArt: array of 0..64 objects ([]; Map Art, see threeD.mapArt: surface: integer (the numbered surface, from 1; a number past the last draws nothing), symbol: name of a document symbol, x: pt (-1000000..1000000, 0; the offset of the art's center from the middle of the surface unrolled flat, around the axis), y: pt (-1000000..1000000, 0; along the profile), scaleX: % (1..10000, 100; of the symbol's own width), scaleY: % (1..10000, 100), rotation: degrees (-360..360, 0; counterclockwise); the art wraps around the surface and is drawn where its outside faces the viewer; wireframe draws no mapped art), mapRuns: bool (false; true numbers the surfaces the maps are placed on part by part: one for each part of the profile between corner anchors, from the first anchor along the path, contour by contour and shape by shape, then for a sweep of more than 0 and less than 360 with cap on the two cut faces, unless the cut has no area; false places them around the whole side as surface 1, in a group the side of the member with the longest profile, as drawings saved before the parts were numbered do; without a map it has no effect, and threeD.mapArt sets it with the first map; past 256 surfaces the side is surface 1 either way), mapShade: bool (false; Shade Artwork: the mapped art takes the tone and highlight of its face), mapInvisible: bool (false; Invisible Geometry: with at least one map, only the mapped art is drawn)}. The profile sweeps round a vertical axis, as Revolve's does, painted with the top fill (else the top stroke); every face is drawn, back to front. The defaults, the surface numbering and the limits are VectorCraft's own.",
            json!({"angle":360.0,"cap":true,"offset":0.0,"edge":"left","rotationX":-21.88,"rotationY":-23.4,"rotationZ":9.06,"perspectiveAngle":0.0,"surface":"plastic","lights":null,"lightRotation":125.26438968275465,"lightHeight":30.0,"lightBehind":false,"lightIntensity":100.0,"ambient":50.0,"highlightIntensity":60.0,"highlightSize":90.0,"blendSteps":25,"shadingColor":"black","shadingCustom":"#000000","preserveSpotColors":false,"mapArt":[],"mapRuns":false,"mapShade":false,"mapInvisible":false}),
        ),
        g(
            CLASSIC_ROTATE,
            "Rotate (Classic)…",
            &["Effect", "3D and Materials", "3D (Classic)"],
            "{rotationX: degrees (-180..180, -21.88), rotationY: degrees (-180..180, -23.4), rotationZ: degrees (-180..180, 9.06; the defaults are the Off-Axis Front position), perspectiveAngle: degrees (0..160, 0; 0 is none, wider brings the eye nearer), surface: none|diffuse (diffuse; none keeps the paint unlit; diffuse lights the art softly), lights: null or array of 1..10 objects (intensity: % 0..100, rotation: degrees -180..180, height: degrees 0..90, behind: bool; overrides the single-light fields; the lights add up; color and softness are not used), lightRotation: degrees (-180..180, 125.26; round the object on the page, 0 on its right, counterclockwise), lightHeight: degrees (0..90, 30; 0 beside the object, 90 straight in front), lightBehind: bool (false; true lights it from behind), lightIntensity: % (0..100, 100), ambient: % (0..100, 50; Ambient Light, the art whichever way it faces), blendSteps: integer (1..256, 25; how many levels the shading is rounded to), shadingColor: black|custom|none|blackOverprint (black; the color the art darkens toward; none keeps the paint; blackOverprint keeps the paint and draws the shading over it as overprinting black, on the black plate), shadingCustom: #rrggbb (#000000; the color shadingColor custom darkens toward), preserveSpotColors: bool (false; a color linked to a spot or global swatch stays a tint of that swatch, with black multiplied and overprinting where the art darkens, so a spot color keeps its plate; it does nothing while shadingColor is custom, and with blackOverprint the art keeps its paint and swatch link whether it is on or off)}. Every fill and stroke turns as one flat plane about the center of the object's bounds, as Rotate's do, each in its own paint, and is seen from either side. The defaults are VectorCraft's own.",
            json!({"rotationX":-21.88,"rotationY":-23.4,"rotationZ":9.06,"perspectiveAngle":0.0,"surface":"diffuse","lights":null,"lightRotation":125.26438968275465,"lightHeight":30.0,"lightBehind":false,"lightIntensity":100.0,"ambient":50.0,"blendSteps":25,"shadingColor":"black","shadingCustom":"#000000","preserveSpotColors":false}),
        ),
        g(
            "convertToShape.rectangle",
            "Rectangle…",
            SHAPE,
            "{relative: bool (true), extraW: pt (18), extraH: pt (18), width: pt (absolute, 100), height: pt (absolute, 100), onArt?: bool (as an effect of a path: the shape is sized from the area its fills and strokes cover and painted by the topmost of them alone; a stroke with a brush counts at its weight; a new effect of a path has it on, and an effect saved without it has it off)}",
            json!({"relative": true, "extraW": 18.0, "extraH": 18.0, "width": 100.0, "height": 100.0}),
        ),
        g(
            "convertToShape.roundedRectangle",
            "Rounded Rectangle…",
            SHAPE,
            "{relative: bool (true), extraW: pt (18), extraH: pt (18), width: pt (absolute, 100), height: pt (absolute, 100), radius: pt (9), onArt?: bool (as for Rectangle)}",
            json!({"relative": true, "extraW": 18.0, "extraH": 18.0, "width": 100.0, "height": 100.0, "radius": 9.0}),
        ),
        g(
            "convertToShape.ellipse",
            "Ellipse…",
            SHAPE,
            "{relative: bool (true), extraW: pt (18), extraH: pt (18), width: pt (absolute, 100), height: pt (absolute, 100), onArt?: bool (as for Rectangle)}",
            json!({"relative": true, "extraW": 18.0, "extraH": 18.0, "width": 100.0, "height": 100.0}),
        ),
        g(
            "distort.freeDistort",
            "Free Distort…",
            DT,
            "{corners: [[x,y]×4] (new positions of the bounding-box corners TL, TR, BR, BL in unit box coordinates; identity [[0,0],[1,0],[1,1],[0,1]]; placed gradients move and scale from the object's bounds to its distorted bounds), version: 0|1 (the map, VectorCraft's own numbering: 1 moves each anchor and each handle by itself, so straight sides stay straight, which Free Distorts read from .ai files get; 0, or none, bends the whole outline, which new Free Distorts get)}",
            json!({"corners": [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]}),
        ),
        g(
            "distort.puckerBloat",
            "Pucker & Bloat…",
            DT,
            "{amount: % -200..200 (0; negative puckers, positive bloats; each anchor moves this share of its way to the center, its handles as far the other way)}",
            json!({"amount": 0.0}),
        ),
        g(
            "distort.roughen",
            "Roughen…",
            DT,
            "{size: 0..10000 (5; 0 keeps the outline and adds its points along it), relative: bool (true: % of size; false: pt), detail: per inch 0..100 (10), points: \"smooth\"|\"corner\", seed: int (0)}",
            json!({"size": 5.0, "relative": true, "detail": 10.0, "points": "smooth", "seed": 0}),
        ),
        g(
            "distort.transform",
            "Transform…",
            DT,
            "{scaleH: % (-100000..100000, 100), scaleV: % (-100000..100000, 100), moveH: pt (-10000000..10000000, 0; right = +), moveV: pt (-10000000..10000000, 0; down = +), rotate: deg (0; counter-clockwise; when the effect turns, reflects or scales the object unevenly, a gradient fitted to the object is fixed to its fit and turns with the object and with each copy), copies: 0..1000 (0; each copy transforms the last again; a group's copies each hold all its members, and a group with a member that carries a geometry, Pathfinder or 3D effect copies each member in its place; placed gradients transform with the object and with each copy), stackOrder: \"below\"|\"above\" (\"below\"; \"below\" paints each copy below the one before with the original on top; \"above\" paints each copy above the one before with the original at the bottom; omitting stackOrder behaves like \"below\" except on a brushed stroke, where omitted keeps copies in one path while an explicit \"below\" or \"above\" splits them into separate objects; on a gradient fill or stroke row with Transform Patterns and Scale Strokes & Effects off, the row stays one path so the order has no effect; before a 3D effect, applies only when a paint differs per copy — gradients, or patterns with Transform Patterns on), reflectX: bool (false; flips left to right), reflectY: bool (false; flips top to bottom), reference: 0..8 (4; the point of the bounds' 9-point grid it scales, rotates and reflects about: 0 top left, 4 centre, 8 bottom right; the bounds take in what the visible raster effects listed before this effect in the same list paint past the art, such as a Drop Shadow, except Rasterize, SVG filters and Radial Blur; VectorCraft's own rule), random: bool (false; each scale goes a random share of the way from 100 % to its value, each move and the angle a random share of theirs, differently for each object and the same on every redraw), objects: bool (true; Transform Objects: off, the geometry stays where it is and makes no copies, and only the two options below apply, once; on, without copies, the raster effects listed before this effect (Rasterize and SVG filters excepted) transform with the art whatever strokes says, with random by the shares the object takes: their sizes scale by the mean scale, a Drop Shadow's offset turns, reflects and scales, a pixel filter's lightDirection or strokeDirection turns and reflects to the nearest choice (at a tie, the one clockwise of it; VectorCraft's own rule), Color Halftone's channel angles turn and reflect with the art (0 to 360), and the patterns of Angled Strokes, Crosshatch, Mezzotint, Halftone Pattern, Grain, Texturizer and De-Interlace turn and reflect with the art and are not stretched; so do the raster effects of the object's fills and strokes and, on a group, those of its members, of their fills and strokes and of their linked opacity masks' art, after their own Transform effects, including those that a member's own Transform effect with copies holds back; on, with copies, each copy of an object or group carries the raster effects listed before this effect in the object's or group's own list, SVG filters included and Rasterize excepted, transformed with the copy), patterns: bool (false; Transform Patterns: pattern fills and strokes transform along; with copies the original keeps its pattern and copy k takes the transformation k times), strokes: bool (false; Scale Strokes & Effects: stroke weights and dashes, and the distances of the effects on the fills and strokes, scale by the mean scale √|scaleH·scaleV|, copy k by its k-th power; raster effects that transform with the art are not scaled again; on a fill or stroke, the effects listed after this effect in that fill's or stroke's own list keep their distances and apply to the transformed art, and with objects off so do the effects before it), moveMap?: [a, b, c, d], scaleSharesSwapped?: bool, referenceMap?: [a, b, c, d] (these three are what the placement of a placed document gave the effect: the map of a random or very long move, whether random takes the shares of the two scales swapped, and the turn or skew of the art, turned back by which the bounds hold the reference point; an edit that picks another reference drops referenceMap), randomSettled?: bool (the values are the ones random took when a placed document was expanded, and a placement still takes the move as that of an effect with random on; an edit that changes a value drops it), _rasterEffects?: [effect, …] (stored when export, Expand Appearance or another command takes raster effects before this effect out of the list and keeps what they paint, not by effect.remove: those raster effects and the Transform effects between them, as effect.list gives them; the bounds take in what these paint in place of what the raster effects still listed paint)}",
            json!({"scaleH": 100.0, "scaleV": 100.0, "moveH": 0.0, "moveV": 0.0, "rotate": 0.0, "copies": 0, "reflectX": false, "reflectY": false, "reference": 4, "random": false, "objects": true, "patterns": false, "strokes": false}),
        ),
        g(
            "distort.tweak",
            "Tweak…",
            DT,
            "{h: amount (10), v: amount (10), relative: bool (true: % of size), anchors: bool (true), in: bool (true), out: bool (true), seed: int (0)}",
            json!({"h": 10.0, "v": 10.0, "relative": true, "anchors": true, "in": true, "out": true, "seed": 0}),
        ),
        g(
            "distort.twist",
            "Twist…",
            DT,
            "{angle: deg (-3600..3600, 10), strokeBounds: bool (false; true: the bounds of a path or compound path, whose center and size the twist takes, take in its strokes)} Outer-circle anchors stay fixed; their handles follow the inward tangent.",
            json!({"angle": 10.0}),
        ),
        g(
            "distort.zigZag",
            "Zig Zag…",
            DT,
            "{size: (-10000..10000, 10), relative: bool (false: pt; true: % of size), ridges: per segment 0..100 (4), points: \"smooth\"|\"corner\"}",
            json!({"size": 10.0, "relative": false, "ridges": 4, "points": "smooth"}),
        ),
        g(
            "path.offsetPath",
            "Offset Path…",
            PATH,
            "{offset: pt (-100000..100000, 10; negative insets), joins: \"miter\"|\"round\"|\"bevel\", miterLimit: (1..500, 4)}",
            json!({"offset": 10.0, "joins": "miter", "miterLimit": 4.0}),
        ),
        g(
            "path.outlineObject",
            "Outline Object",
            PATH,
            "{} type is drawn, exported and expanded as its glyph outlines and stays editable, and the effects after it reshape those outlines; paths and images do not change. On an image's own fill or stroke it gives the outline of the image's pixels that are at least half opaque (VectorCraft's own cutoff), and nothing when no pixel is; it gives the image's frame when the image has no transparency, its pixels can't be read, or the image or its outline is too large to trace",
            json!({}),
        ),
        g(
            "path.outlineStroke",
            "Outline Stroke",
            PATH,
            "{width?: pt (defaults to the stroke's weight), onArt?: bool (as an effect of a path: its fills stay and each stroke becomes its outline, filled with the stroke's paint; a stroke with a brush or with a gradient along or across it stays as it is; a new effect of a path has it on, and an effect saved without it has it off)} the outline of the stroke the effect is on (on a fill or the object: the top stroke), with its caps, joins, dashes, alignment, width profile and arrowheads",
            json!({}),
        ),
        g("stylize.roundCorners", "Round Corners…", STYLIZE, "{radius: pt (10)}", json!({"radius": 10.0})),
        g(crate::VECTOR_BEVEL, "Vector Bevel…", STYLIZE, crate::vector_bevel::params_doc(), crate::vector_bevel::defaults()),
        g(
            "stylize.scribble",
            "Scribble…",
            STYLIZE,
            "{angle: deg (30; counterclockwise from level, so the lines rise to the right at 30; stored above -180 and up to 180: 270 becomes -90, -180 becomes 180), overlap: pt (0; Path Overlap: a positive value extends each line beyond the path, a negative one ends it inside), overlapVariation: pt (0..100, 0.5; how far each line's ends move along it), strokeWidth: pt (0.01..1000, 3), curviness: % (0..100, 5), curvinessVariation: % (0..100, 0; how far each turn's curviness moves from curviness), spacing: pt (at least 0.1, 5; the distance between the lines), spacingVariation: pt (0..100, 0.5; how far each line's ends move across it), variation: pt (the earlier form, read as overlapVariation and spacingVariation unless those are given), seed: int (0), onArt?: bool (as an effect of a path: each fill and the area of each stroke is scribbled in its own paint, and the lines have no stroke; a stroke with a brush or with a gradient along or across it stays as it is; a new effect of a path has it on, and an effect saved without it has it off)} (simplified: a single hatching scribble outlined to a filled shape)",
            json!({"angle": 30.0, "overlap": 0.0, "overlapVariation": 0.5, "strokeWidth": 3.0, "curviness": 5.0, "curvinessVariation": 0.0, "spacing": 5.0, "spacingVariation": 0.5, "seed": 0}),
        ),
        r(
            "stylize.dropShadow",
            "Drop Shadow…",
            STYLIZE,
            "{mode: blend mode (\"multiply\"; normal, darken, multiply, colorBurn, lighten, screen, colorDodge, overlay, softLight, hardLight, difference, exclusion, hue, saturation, color or luminosity, in any letter case), opacity: % (0..100, 75), x: pt (-10000..10000, 7), y: pt (-10000..10000, 7), blur: pt (0..1000, 5), shade: \"color\"|\"darkness\" (\"color\"), color: \"#rrggbb\" (\"#000000\"), darkness: % (0..100, 100)} (shade \"darkness\": use d = darkness / 100 on the source colors before document color conversion and blur; RGB channels become max(0, channel - d), CMYK keeps C/M/Y and sets K to min(1, K + d), and Gray sets its black component to min(1, K + d). The near-100% endpoint is gray black. Shadow opacity remains separate)",
            json!({"mode": "multiply", "opacity": 75.0, "x": 7.0, "y": 7.0, "blur": 5.0, "shade": "color", "color": "#000000", "darkness": 100.0}),
        ),
        r(
            "stylize.innerGlow",
            "Inner Glow…",
            STYLIZE,
            "{mode: blend mode (\"screen\"; one of Drop Shadow's modes), opacity: % (0..100, 75), blur: pt (0..1000, 5), color: \"#rrggbb\" (\"#ffffff\"), source: \"center\"|\"edge\" (\"edge\")}",
            json!({"mode": "screen", "opacity": 75.0, "blur": 5.0, "color": "#ffffff", "source": "edge"}),
        ),
        r(
            "stylize.outerGlow",
            "Outer Glow…",
            STYLIZE,
            "{mode: blend mode (\"screen\"; one of Drop Shadow's modes), opacity: % (0..100, 75), blur: pt (0..1000, 5), color: \"#rrggbb\" (\"#ffff00\")}",
            json!({"mode": "screen", "opacity": 75.0, "blur": 5.0, "color": "#ffff00"}),
        ),
        r(
            "stylize.feather",
            "Feather…",
            STYLIZE,
            "{radius: pt (0..1000, 5), wide?: bool (false; keeps art with an outline sharp and fades its corners and narrow parts more than straight sides, as the Feather of an opened .ai file does; art without an outline blurs either way)}",
            json!({"radius": 5.0}),
        ),
        r(
            "blur.gaussian",
            "Gaussian Blur…",
            BLUR,
            "{radius: pt (0..1000, 5), linear?: bool (false; blurs the colours in linear light, as an SVG filter with color-interpolation-filters=\"linearRGB\" does)}",
            json!({"radius": 5.0}),
        ),
        r(
            "artistic.coloredPencil",
            "Colored Pencil…",
            ARTISTIC,
            "{pencilWidth: pt 1..24 (4; wider bands of pencil along the edges), strokePressure: 0..15 (8; how much paper the lines hide: most of it from 8 up in busy areas, all of it from 12 up along edges), paperBrightness: 0..50 (25; black paper to white), _textureBasis?: [a, b, c, d] (stored texture frame; four finite coefficients with a finite inverse)} redraws the object in crossed diagonal pencil lines of its own colors over its edges and busy areas; its flat areas stay plain gray paper, which also shows on colors lighter than those around them. A later Transform effect carries the lines when it moves the art once. Coverage is kept. Original visual approximation; chosen VectorCraft defaults.",
            json!({"pencilWidth": 4.0, "strokePressure": 8.0, "paperBrightness": 25.0}),
        ),
        r(
            "artistic.cutout",
            "Cutout…",
            ARTISTIC,
            "{levels: 2..8 (4; how many steps of tone the object is cut into), edgeSimplicity: 0..10 (4; simpler outlines, and small pieces join their neighbors), edgeFidelity: 1..3 (2; outlines closer to the art)} redraws the object as flat, straight-sided pieces of colored paper, one for each area of one tone (the mean of red, green and blue) in the average color of that area, keeping its coverage. Original visual approximation; chosen VectorCraft defaults.",
            json!({"levels": 4.0, "edgeSimplicity": 4.0, "edgeFidelity": 2.0}),
        ),
        r(
            "artistic.dryBrush",
            "Dry Brush…",
            ARTISTIC,
            "{brushSize: 1..10 (2; wider dabs), brushDetail: 0..10 (8; more detail paints narrower dabs), texture: 1..3 (1; stronger colours in the dabs at 3)} repaints the object in small flat dabs that meet at crisp borders, keeping its coverage. Original visual approximation; chosen VectorCraft defaults.",
            json!({"brushSize": 2.0, "brushDetail": 8.0, "texture": 1.0}),
        ),
        r(
            "artistic.filmGrain",
            "Film Grain…",
            ARTISTIC,
            "{grain: 0..20 (4; how strongly each point is mixed with a random tone), highlightArea: 0..20 (0; widens the range of tones that are lightened), intensity: 0..10 (10; how far the lightest tones of the object are lightened)} covers the object with fine grain in its own hues, as strong in the shadows as in the lights, and lightens its lightest tones to full brightness. The transparent part of the object's bounds counts as white among its tones. The grain is a point wide and moves with the object. Coverage is kept. Grain 0 with intensity 0 leaves the art unchanged. Original visual approximation; chosen VectorCraft defaults.",
            json!({"grain": 4.0, "highlightArea": 0.0, "intensity": 10.0}),
        ),
        r(
            "artistic.fresco",
            "Fresco…",
            ARTISTIC,
            "{brushSize: 1..10 (2; wider brush dabs and rims), brushDetail: 0..10 (8; more detail paints narrower dabs), texture: 1..3 (1; busy areas and rims darken more)} repaints the object in short, coarse dabs on dark plaster: the darkest fifth of its tones turns black, the lightest fifth white, and busy areas darken. A shape gets a dark rim where it meets a lighter one, and a thin dark line on white spreads into a gray band, which a brush of 8 or more drops. The transparent part of the object's bounds counts as white among its tones. A tone that fills over four fifths of the object turns black in RGB unless its red, green or blue is at full strength, as in white and pure red. In a CMYK document that tone stays. Coverage is kept. Original visual approximation; chosen VectorCraft defaults.",
            json!({"brushSize": 2.0, "brushDetail": 8.0, "texture": 1.0}),
        ),
        r(
            "artistic.neonGlow",
            "Neon Glow…",
            ARTISTIC,
            "{glowSize: -24..24 (5; from 0 up the light areas glow around darker ones, below 0 the dark areas glow; farther from 0 spreads the glow wider), glowBrightness: 0..50 (15; a brighter glow that reaches farther, and no color at 0), color: \"#rrggbb\" (\"#0000ff\"; the glow's color)} redraws the object in grays that glow white and then color around its darker shapes and stay dark in the middle of wide light areas, keeping its coverage. Original visual approximation; chosen VectorCraft defaults.",
            json!({"glowSize": 5.0, "glowBrightness": 15.0, "color": "#0000ff"}),
        ),
        r(
            "artistic.paintDaubs",
            "Paint Daubs…",
            ARTISTIC,
            "{brushSize: pt 1..50 (8; width of the dabs), sharpness: 0..40 (7; sharpens the dabs' borders), brushType: \"simple\"|\"lightRough\"|\"darkRough\"|\"wideSharp\"|\"wideBlurry\"|\"sparkle\" (\"simple\"; light or dark bristle marks, wider dabs, or bright specks on light areas)} repaints the object in thick dabs in which lighter paint covers darker, keeping its coverage. Original visual approximation; chosen VectorCraft defaults.",
            json!({"brushSize": 8.0, "sharpness": 7.0, "brushType": "simple"}),
        ),
        r(
            "artistic.paletteKnife",
            "Palette Knife…",
            ARTISTIC,
            "{strokeSize: pt 1..50 (25; width of the patches), strokeDetail: 1..3 (3; whole numbers; less detail rounds the patches' outlines), softness: 0..10 (0; blurs the patches)} lays the object's colours on in broad flat patches, each of the commonest tone around it, and blends their hues, keeping its coverage. Original visual approximation; chosen VectorCraft defaults.",
            json!({"strokeSize": 25.0, "strokeDetail": 3.0, "softness": 0.0}),
        ),
        r(
            "artistic.plasticWrap",
            "Plastic Wrap…",
            ARTISTIC,
            "{highlightStrength: 0..20 (15; brighter highlights), detail: 0..15 (9; fainter edges fold the plastic too), smoothness: 1..15 (7; wider, softer folds)} wraps the object in a shiny film that bulges over its middle and folds along its edges, white where it shines, keeping its coverage. highlightStrength 0 leaves the art unchanged. Original visual approximation; chosen VectorCraft defaults.",
            json!({"highlightStrength": 15.0, "detail": 9.0, "smoothness": 7.0}),
        ),
        r(
            "artistic.posterEdges",
            "Poster Edges…",
            ARTISTIC,
            "{edgeThickness: 0..10 (2; wider lines), edgeIntensity: 0..10 (1; darker lines on fainter edges), posterization: 0..6 (2; whole numbers; 2^(posterization + 1) even steps of tone, down to black)} reduces the object's tones, keeping their hues, and draws black lines on the darker side of its edges and along its outline, keeping its coverage. A tone is a color's largest channel, so pure hues and white meet without a line. Original visual approximation; chosen VectorCraft defaults.",
            json!({"edgeThickness": 2.0, "edgeIntensity": 1.0, "posterization": 2.0}),
        ),
        r(
            "artistic.roughPastels",
            "Rough Pastels…",
            ARTISTIC,
            "{strokeLength: 0..40 (6; longer pastel strokes), strokeDetail: 1..20 (4; stronger contrast in the strokes), texture: \"brick\"|\"burlap\"|\"canvas\"|\"sandstone\"|\"loaded\" (\"canvas\"; \"loaded\" draws the image in textureImage and draws Canvas when there is none; the others are surfaces made in code), textureImage?: {path} | {name?, dataBase64} | string (Load Texture…: an image file that File › Place reads, within the renderer's pixel allowance, stored as its gray levels in a grayscale PNG in base64; a file sets texture to \"loaded\" unless texture is given, and the stored string, as effect.list gives it, is kept as it is), scaling: % 50..200 (100), relief: 0..50 (20), lightDirection: \"bottom\"|\"bottomLeft\"|\"left\"|\"topLeft\"|\"top\"|\"topRight\"|\"right\"|\"bottomRight\" (\"bottom\"), invert: bool (false), _textureBasis?: [a, b, c, d] (stored texture frame; four finite coefficients with a finite inverse)} drags the object's colors up to the right in pastel strokes that show in the hollows of a textured surface, while its raised parts keep more of the object's detail; flat areas stay nearly plain. A later Transform effect carries the strokes and the surface when it moves the art once. Coverage is kept. A loaded texture lies one image pixel per point at 100 %, centered on the object's center and repeated; each pixel's luma is the surface's height, from 0 for black to 1 pt for white, and a transparent pixel counts as middle gray. Slider ranges follow the documented controls; numeric defaults are chosen for VectorCraft and are not verified against proprietary defaults.",
            json!({
                "strokeLength": 6.0,
                "strokeDetail": 4.0,
                "texture": "canvas",
                "scaling": 100.0,
                "relief": 20.0,
                "lightDirection": "bottom",
                "invert": false
            }),
        ),
        r(
            "artistic.smudgeStick",
            "Smudge Stick…",
            ARTISTIC,
            "{strokeLength: 0..10 (2; length of the short diagonal strokes), highlightArea: 0..20 (0; widens the range of tones that are lightened), intensity: 0..10 (10; how far the lightest tones of the object are lightened), _textureBasis?: [a, b, c, d] (stored texture frame; four finite coefficients with a finite inverse)} smudges the darker tones into the lighter ones along short strokes that fall to the right, which a later Transform effect carries when it moves the art once, each pixel in its own hue; the lightest areas become brighter and lose detail. The transparent part of the object's bounds counts as white among its tones. Coverage is kept. Original visual approximation; chosen VectorCraft defaults.",
            json!({"strokeLength": 2.0, "highlightArea": 0.0, "intensity": 10.0}),
        ),
        r(
            "artistic.sponge",
            "Sponge…",
            ARTISTIC,
            "{brushSize: 0..10 (2; larger blobs and less detail), definition: 0..25 (12; how strongly lighter and darker blobs contrast), smoothness: 1..15 (5; simpler blobs and less detail)} paints the object as if dabbed with a sponge, in flat, crisp-edged blobs of two tones, one lighter and one darker than its colours, which a small brush evens out towards the middle first. Coverage is kept. Original visual approximation; chosen VectorCraft defaults.",
            json!({"brushSize": 2.0, "definition": 12.0, "smoothness": 5.0}),
        ),
        r(
            "artistic.underpainting",
            "Underpainting…",
            ARTISTIC,
            "{brushSize: 0..40 (6; a wider brush, which leaves out more detail), textureCoverage: 0..40 (16; more of the surface shows), texture: \"brick\"|\"burlap\"|\"canvas\"|\"sandstone\" (\"canvas\"; surfaces made in code), scaling: % 50..200 (100), relief: 0..50 (4), lightDirection: \"bottom\"|\"bottomLeft\"|\"left\"|\"topLeft\"|\"top\"|\"topRight\"|\"right\"|\"bottomRight\" (\"top\"), invert: bool (false; turns the surface's heights over), _textureBasis?: [a, b, c, d] (stored texture frame; four finite coefficients with a finite inverse)} lays the object in with a broad, soft brush that leaves out thin marks, over a textured ground that shows within the brush's reach of an edge between two tones and not in flat areas or between hues as light as each other, keeping its coverage. A later Transform effect carries the surface when it moves the art once. Slider ranges follow the documented controls; numeric defaults are chosen for VectorCraft and are not verified against proprietary defaults. Original visual approximation.",
            json!({
                "brushSize": 6.0,
                "textureCoverage": 16.0,
                "texture": "canvas",
                "scaling": 100.0,
                "relief": 4.0,
                "lightDirection": "top",
                "invert": false
            }),
        ),
        r(
            "artistic.watercolor",
            "Watercolor…",
            ARTISTIC,
            "{brushDetail: 1..14 (9; the larger, the more detail stays), shadowIntensity: 0..10 (1; turns more of the dark tones black), texture: 1..3 (1; whole numbers; above 1, tide lines beside the edges, brighter paper, and patches in uneven light paint)} paints the object in flat, round washes with darker borders, and dark flecks in the dark ones, its tones spread from black to white; an object of a single color that fills its bounds keeps it, and otherwise the transparent part of them counts as white. Coverage is kept. Original visual approximation; chosen VectorCraft defaults.",
            json!({"brushDetail": 9.0, "shadowIntensity": 1.0, "texture": 1.0}),
        ),
        r(
            "blur.radial",
            "Radial Blur…",
            BLUR,
            "{amount: 1..100 (10; spin: an arc of `amount`°, zoom: the content scaled by up to about ±amount/2 %), method: \"spin\"|\"zoom\" (\"spin\"), quality: \"draft\"|\"good\"|\"best\" (\"good\"; 4, 16 or 32 samples a pixel, the fewer the grainier), centerX: 0..1 (0.5; the Blur Center across the object's bounds, 0 their left edge), centerY: 0..1 (0.5; the Blur Center down the object's bounds, 0 their top edge)} blurs around the Blur Center, which moves and scales with the object. A centerX or centerY outside 0..1 is refused",
            json!({"amount": 10.0, "method": "spin", "quality": "good", "centerX": 0.5, "centerY": 0.5}),
        ),
        r(
            "blur.smart",
            "Smart Blur…",
            BLUR,
            "{radius: pt 0.1..100 (3), threshold: levels 0.1..100 (25; only colors within this limit blur together, the closer the more; above 25, the blur limit grows more slowly at 5 times the square root of the threshold, or 50 levels at 100), quality: \"low\"|\"medium\"|\"high\" (\"medium\"; the object is blurred 2, 3 or 4 times over), blurMode: \"normal\"|\"edgeOnly\"|\"overlayEdge\" (\"normal\"; edgeOnly: the edges in white on black, overlayEdge: the edges in white over the blur)}. A pixel is on an edge when one of the pixels the search reads within the radius (all of them for a small radius, a grid of samples for a wide one) or one of its four nearest pixels differs from it by more than the full threshold in a channel and its channels (alpha included) add up to at least that pixel's, so a step gives a line about as wide as the radius, and at least one pixel wide, on the side with the larger sum; the white and the black keep each pixel's coverage",
            json!({"radius": 3.0, "threshold": 25.0, "quality": "medium", "blurMode": "normal"}),
        ),
        r(
            "brushStrokes.accentedEdges",
            "Accented Edges…",
            BRUSH_STROKES,
            "{edgeWidth: pt 1..14 (2), edgeBrightness: 0..50 (38; above 25 the edges turn lighter, below 25 darker), smoothness: 1..15 (5; smooths the object first, and detail smaller than about this many points goes)} smooths the object and draws bands of light or dark along its edges, the stronger the edge the lighter or darker, in the edge's own hue",
            json!({"edgeWidth": 2.0, "edgeBrightness": 38.0, "smoothness": 5.0}),
        ),
        r(
            "brushStrokes.angledStrokes",
            "Angled Strokes…",
            BRUSH_STROKES,
            "{directionBalance: 0..100 (50; 0: every stroke a left diagonal, 100: every stroke a right diagonal, between: dark areas right, light areas left), strokeLength: pt 3..50 (15), sharpness: 0..10 (3; brings the strokes out), _textureBasis?: [a, b, c, d] (stored texture frame; four finite coefficients with a finite inverse)} repaints the object with diagonal strokes, the light areas' going the opposite way to the dark areas'; flat color stays flat and the object keeps its shape. A later Transform effect carries both directions when it moves the art once",
            json!({"directionBalance": 50.0, "strokeLength": 15.0, "sharpness": 3.0}),
        ),
        r(
            "brushStrokes.crosshatch",
            "Crosshatch…",
            BRUSH_STROKES,
            "{strokeLength: pt 3..50 (9), sharpness: 0..20 (6), strength: 1..3 (1; passes of hatching, each stronger), _textureBasis?: [a, b, c, d] (stored texture frame; four finite coefficients with a finite inverse)} redraws the object in strokes along both diagonals at once: its detail turns into hatching, lines thinner than the strokes are long can go, flat color stays flat and the object keeps its shape. A later Transform effect carries both directions when it moves the art once",
            json!({"strokeLength": 9.0, "sharpness": 6.0, "strength": 1.0}),
        ),
        r(
            "brushStrokes.darkStrokes",
            "Dark Strokes…",
            BRUSH_STROKES,
            "{balance: 0..10 (5; the higher, the more of the object counts as dark), blackIntensity: 0..10 (6; the darkest 5% of the object's bounds per step turn black), whiteIntensity: 0..10 (2; the lightest 5% per step turn as light as their hue allows), _textureBasis?: [a, b, c, d] (stored texture frame; four finite coefficients with a finite inverse)} paints the dark areas in short strokes that thicken their dark lines and the light areas in long ones, and stretches the tones to black and white. A later Transform effect carries both directions when it moves the art once. What the object leaves clear of its bounds counts as white. A flat fill turns as a whole, a light one too when the share reaches into it, and white stays white. At 0 an intensity leaves its end of the tones alone, and an object of a single tone keeps its color",
            json!({"balance": 5.0, "blackIntensity": 6.0, "whiteIntensity": 2.0}),
        ),
        r(
            "brushStrokes.inkOutlines",
            "Ink Outlines…",
            BRUSH_STROKES,
            "{strokeLength: pt 1..50 (4), darkIntensity: 0..50 (20; the darkest percent of the object's bounds that turn black), lightIntensity: 0..50 (10; the lightest percent that turn as light as their hue allows), _textureBasis?: [a, b, c, d] (stored texture frame; four finite coefficients with a finite inverse)} redraws the object in pen and ink: its strong edges, where the brightest channel changes, as a black line on each side, the one on white only along soft edges, and its dark detail as fine gray lines. A later Transform effect carries the diagonals of its strokes when it moves the art once. What the object leaves clear of its bounds counts as white. A flat fill turns as a whole, a light one too when the share reaches into it, and white stays white. At 0 an intensity leaves its end of the tones alone, and an object of a single tone keeps its color",
            json!({"strokeLength": 4.0, "darkIntensity": 20.0, "lightIntensity": 10.0}),
        ),
        r(
            "brushStrokes.spatter",
            "Spatter…",
            BRUSH_STROKES,
            "{sprayRadius: pt 0..25 (10; colors scattered up to 1.4 × its square root along each axis), smoothness: 1..15 (5; larger, smoother clumps)} renders the object as if sprayed with a spatter airbrush, within its own shape",
            json!({"sprayRadius": 10.0, "smoothness": 5.0}),
        ),
        r(
            "brushStrokes.sprayedStrokes",
            "Sprayed Strokes…",
            BRUSH_STROKES,
            "{strokeLength: pt 0..20 (12), sprayRadius: pt 0..25 (7; colors moved up to 0.6 × this along the strokes and 0.25 × across them; 0 leaves the object as it is), strokeDirection: \"rightDiagonal\"|\"horizontal\"|\"leftDiagonal\"|\"vertical\" (\"rightDiagonal\")} repaints the object with sprayed strokes of its own colors, within its own shape",
            json!({"strokeLength": 12.0, "sprayRadius": 7.0, "strokeDirection": "rightDiagonal"}),
        ),
        r(
            "brushStrokes.sumiE",
            "Sumi-e…",
            BRUSH_STROKES,
            "{strokeWidth: pt 3..15 (10; wider outlines), strokePressure: 0..15 (2; wider and darker outlines), contrast: 0..40 (16; more of the object turns black, and more as light as its hue allows), _textureBasis?: [a, b, c, d] (stored texture frame; four finite coefficients with a finite inverse)} paints the object in the Japanese style, as if with a wet brush full of black ink on rice paper: soft diagonal strokes and black outlines on the dark side of its edges, where the brightest channel changes, the colors running a little into each other and the object keeping its shape. A later Transform effect carries the strokes when it moves the art once. What the object leaves clear of its bounds counts as white. Lines thinner than the strokes are long can go. At contrast 0 no share of the object turns black or lighter, and an object of a single tone keeps its color",
            json!({"strokeWidth": 10.0, "strokePressure": 2.0, "contrast": 16.0}),
        ),
        r(
            "distort.diffuseGlow",
            "Diffuse Glow…",
            DISTORT,
            "{graininess: 0..10 (6; how much grain roughens the glow), glowAmount: 0..20 (10; the higher, the darker the areas that glow), clearAmount: 0..20 (15; the higher, the more of the image stays clear of glow)} renders the object as if seen through a soft diffusion filter: a wide glow turns its light areas white, and small dark details in them fade. The glow is as light as the object looks on white paper, so a shape fades at its outline; the object keeps its shape",
            json!({"graininess": 6.0, "glowAmount": 10.0, "clearAmount": 15.0}),
        ),
        r(
            "distort.glass",
            "Glass…",
            DISTORT,
            "{distortion: 0..20 (5; how far the glass shifts the colors, up to 3 pt a step), smoothness: 1..15 (3; larger bumps in Frosted, gentler slopes in the others), texture: \"blocks\"|\"canvas\"|\"frosted\"|\"tinyLens\"|\"loaded\" (\"frosted\"; \"loaded\" draws the image in textureImage and draws Frosted when there is none; the others are surfaces made in code), textureImage?: {path} | {name?, dataBase64} | string (Load Texture…: an image file that File › Place reads, within the renderer's pixel allowance, stored as its gray levels in a grayscale PNG in base64; a file sets texture to \"loaded\" unless texture is given, and the stored string, as effect.list gives it, is kept as it is), scaling: % 50..200 (100), invert: bool (false; turns the surface's heights over), _textureBasis?: [a, b, c, d] (stored texture frame; four finite coefficients with a finite inverse)} makes the object look as if seen through glass; the object keeps its shape. A later Transform effect carries the surface when it moves the art once. A loaded texture lies one image pixel per point at 100 %, centered on the object's center and repeated; each pixel's luma is the surface's height, from 0 for black to 1 pt for white, and a transparent pixel counts as middle gray",
            json!({"distortion": 5.0, "smoothness": 3.0, "texture": "frosted", "scaling": 100.0, "invert": false}),
        ),
        r(
            "distort.oceanRipple",
            "Ocean Ripple…",
            DISTORT,
            "{rippleSize: 1..15 (9; larger ripples that shift the colors farther), rippleMagnitude: 0..20 (9; how far), _textureBasis?: [a, b, c, d] (stored texture frame; four finite coefficients with a finite inverse)} adds randomly spaced ripples, as if the object were under water: patches of it show colors from farther inside. A later Transform effect carries the ripples when it moves the art once. The object keeps its shape",
            json!({"rippleSize": 9.0, "rippleMagnitude": 9.0}),
        ),
        r(
            "sharpen.unsharpMask",
            "Unsharp Mask…",
            SHARPEN,
            "{amount: % 1..500 (50), radius: pt 0.1..250 (1; σ of the blur edges are found against), threshold: levels 0..255 (0; smaller differences are left alone)}",
            json!({"amount": 50.0, "radius": 1.0, "threshold": 0.0}),
        ),
        r(
            "sketch.basRelief",
            "Bas Relief…",
            SKETCH,
            "{detail: 1..15 (13; the larger, the finer the features that stay), smoothness: 1..15 (3; rounds the carving), lightDirection: \"bottom\"|\"bottomLeft\"|\"left\"|\"topLeft\"|\"top\"|\"topRight\"|\"right\"|\"bottomRight\" (\"bottom\"; where the light comes from)} carves the object in low relief: flat areas run from white on the side facing the light to black on the other, edges that get lighter towards the light turn white and those that get darker turn black. Coverage is kept. Original visual approximation; chosen VectorCraft defaults.",
            json!({"detail": 13.0, "smoothness": 3.0, "lightDirection": "bottom"}),
        ),
        r(
            "sketch.chalkCharcoal",
            "Chalk & Charcoal…",
            SKETCH,
            "{chalkArea: 0..20 (6; how far the white chalk reaches from the highlights into the midtones, 0 for none), charcoalArea: 0..20 (6; how far the black charcoal reaches from the shadows into the midtones, 0 for none), strokePressure: 0..5 (1; how strongly both cover the paper), _textureBasis?: [a, b, c, d] (stored texture frame; four finite coefficients with a finite inverse)} redraws the object on mid-gray paper: light areas in strokes of white chalk that rise to the right, dark areas in strokes of black charcoal that fall to the right, bare paper in between, keeping its coverage. A later Transform effect carries the strokes when it moves the art once. Original visual approximation from public documentation; chosen VectorCraft ranges and defaults.",
            json!({"chalkArea": 6.0, "charcoalArea": 6.0, "strokePressure": 1.0}),
        ),
        r(
            "sketch.charcoal",
            "Charcoal…",
            SKETCH,
            "{thickness: 1..7 (1; above 1, dark flat areas get an outline inside their edges with lighter art, which widens with it), detail: 0..5 (5; the larger, the finer the features it follows), lightDarkBalance: 0..100 (50; the larger, the lighter the tones that take charcoal), _textureBasis?: [a, b, c, d] (stored texture frame; four finite coefficients with a finite inverse)} redraws the object in black charcoal on white paper: dark areas full of detail are hatched along both diagonals with thin lines around the strokes, and an edge that rises to the right gets a line. A later Transform effect carries the hatching and those lines when it moves the art once. What is left of flat areas and light ones stays white. Coverage is kept. Original visual approximation; chosen VectorCraft defaults.",
            json!({"thickness": 1.0, "detail": 5.0, "lightDarkBalance": 50.0}),
        ),
        r(
            "sketch.chrome",
            "Chrome…",
            SKETCH,
            "{detail: 0..10 (4; finer relief on the surface), smoothness: 0..10 (7; evens the surface)} treats the object as polished chrome in grays: its light areas are high, its dark areas low, and the slopes between them mirror the rest of the object in bent bands, keeping its coverage. Original visual approximation; chosen VectorCraft defaults.",
            json!({"detail": 4.0, "smoothness": 7.0}),
        ),
        r(
            "sketch.conteCrayon",
            "Conté Crayon…",
            SKETCH,
            "{foregroundLevel: 0..20 (11; how far the black crayon reaches from the shadows into the midtones), backgroundLevel: 0..20 (7; how far the white crayon reaches from the highlights into the midtones), texture: \"brick\"|\"burlap\"|\"canvas\"|\"sandstone\" (\"canvas\"; the paper's surface, made in code), scaling: % 50..200 (100), relief: 0..50 (4; how strongly the surface breaks up the crayons), lightDirection: \"bottom\"|\"bottomLeft\"|\"left\"|\"topLeft\"|\"top\"|\"topRight\"|\"right\"|\"bottomRight\" (\"top\"), invert: bool (false; turns the surface's heights over), _textureBasis?: [a, b, c, d] (stored texture frame; four finite coefficients with a finite inverse)} redraws the object in a dense black crayon in its dark areas and a pure white crayon in its light areas, on mid-gray paper. The slopes of the paper's surface facing the light take more white and those behind them more black. A later Transform effect carries the paper's surface when it moves the art once. Coverage is kept. Original visual approximation; chosen VectorCraft ranges and defaults.",
            json!({
                "foregroundLevel": 11.0,
                "backgroundLevel": 7.0,
                "texture": "canvas",
                "scaling": 100.0,
                "relief": 4.0,
                "lightDirection": "top",
                "invert": false
            }),
        ),
        r(
            "sketch.graphicPen",
            "Graphic Pen…",
            SKETCH,
            "{strokeLength: 1..15 (15; the larger, the longer the strokes), lightDarkBalance: 0..100 (50; more black when higher), strokeDirection: \"rightDiagonal\"|\"horizontal\"|\"leftDiagonal\"|\"vertical\" (\"rightDiagonal\")} redraws the object in fine lines of black ink on white paper: dark areas fill with ink, light ones stay white and the midtones break into strokes, keeping its coverage. Original visual approximation; chosen VectorCraft ranges and defaults.",
            json!({"strokeLength": 15.0, "lightDarkBalance": 50.0, "strokeDirection": "rightDiagonal"}),
        ),
        r(
            "sketch.halftonePattern",
            "Halftone Pattern…",
            SKETCH,
            "{size: 1..12 (1; the screen's dots, rings or lines lie 4 x size + 2 points apart), contrast: 0..50 (5; hardens the tones and the screen, 50 draws pure black and white), patternType: \"circle\"|\"dot\"|\"line\" (\"dot\"; rings round the object's center, dots in staggered rows, horizontal lines), _textureBasis?: [a, b, c, d] (stored texture frame; four finite coefficients with a finite inverse)} redraws the object in grays under a soft halftone screen, its darkest tones black and its lightest white (what it leaves open within its bounds counts as white; an object of nearly even tones keeps them), keeping its coverage. A later Transform effect carries the screen when it moves the art once.Original visual approximation from the public Sketch effects reference; chosen VectorCraft ranges and defaults.",
            json!({"size": 1.0, "contrast": 5.0, "patternType": "dot"}),
        ),
        r(
            "sketch.notePaper",
            "Note Paper…",
            SKETCH,
            "{imageBalance: 0..50 (25; the tone the two papers are split at, the higher, the more is dark paper), graininess: 0..10 (10; how rough the paper is), relief: 0..50 (11; how strongly the grain and the edges stand out), _textureBasis?: [a, b, c, d] (stored texture frame; four finite coefficients with a finite inverse)} cuts the object from a light and a dark gray paper with a grain, embossed and lit from the top, keeping its coverage. A later Transform effect carries the grain and the light when it moves the art once. Original visual approximation; chosen VectorCraft defaults.",
            json!({"imageBalance": 25.0, "graininess": 10.0, "relief": 11.0}),
        ),
        r(
            "sketch.photocopy",
            "Photocopy…",
            SKETCH,
            "{detail: 1..24 (7; the larger, the more of each dark area copies), darkness: 1..50 (8; how dense the black is)} copies the object in black on white: what is darker than its surroundings prints, so large dark areas copy darkest along their edges and fade to white inside. Coverage is kept. Original visual approximation; chosen VectorCraft defaults.",
            json!({"detail": 7.0, "darkness": 8.0}),
        ),
        r(
            "sketch.plaster",
            "Plaster…",
            SKETCH,
            "{imageBalance: 1..50 (20; the tone below which areas are raised, the higher, the more is raised), smoothness: 1..15 (2; higher values simplify the shapes), lightDirection: \"bottom\"|\"bottomLeft\"|\"left\"|\"topLeft\"|\"top\"|\"topRight\"|\"right\"|\"bottomRight\" (\"top\")} molds the object in gray plaster lit from that direction: dark areas are raised as black shapes with a bright slope facing the light and a dark one behind, and the light areas run from white near the light to black far from it. Coverage is kept. In CMYK documents, Plaster reads the art from all of its inks and separates the finished relief once. Original visual approximation; chosen VectorCraft defaults.",
            json!({"imageBalance": 20.0, "smoothness": 2.0, "lightDirection": "top"}),
        ),
        r(
            "sketch.reticulation",
            "Reticulation…",
            SKETCH,
            "{density: 0..50 (12; the larger, the more of the midtones turn light), foregroundLevel: 0..50 (40; darkens the shadows), backgroundLevel: 0..50 (5; lightens the highlights)} redraws the object in the gray grain of wrinkled film: the shadows are dark clumps between darker cracks and the highlights are light with a sparse grain, keeping its coverage. At the default levels an object of nearly even dark or middle tones stays dark all over. Original visual approximation; chosen VectorCraft defaults.",
            json!({"density": 12.0, "foregroundLevel": 40.0, "backgroundLevel": 5.0}),
        ),
        r(
            "sketch.stamp",
            "Stamp…",
            SKETCH,
            "{lightDarkBalance: 0..50 (25; the larger, the more of the object prints black), smoothness: 1..50 (5; rounds the shapes)} simplifies the object to solid black and white, as a rubber stamp would print it: the darkest areas print whole, and lighter ones where they are darker than their surroundings, so a large even area beside lighter art prints as an outline. Coverage is kept. Original visual approximation; chosen VectorCraft defaults.",
            json!({"lightDarkBalance": 25.0, "smoothness": 5.0}),
        ),
        r(
            "sketch.tornEdges",
            "Torn Edges…",
            SKETCH,
            "{imageBalance: 0..50 (25; the tone black and white are split at, the higher, the more is black), smoothness: 0..15 (11; higher values narrow the ragged edges and keep smaller pieces), contrast: 0..20 (17; 20 is pure black and white)} redraws the object in high-contrast black and white with torn, ragged edges along its tones, keeping its coverage. Original visual approximation; chosen VectorCraft defaults.",
            json!({"imageBalance": 25.0, "smoothness": 11.0, "contrast": 17.0}),
        ),
        r(
            "sketch.waterPaper",
            "Water Paper…",
            SKETCH,
            "{fiberLength: pt 3..50 (15; how far the colors flow along the paper's fibers), brightness: 0..100 (60; 50 leaves the colors' brightness), contrast: 0..100 (80; 50 leaves the colors' contrast), _textureBasis?: [a, b, c, d] (stored texture frame; four finite coefficients with a finite inverse)} paints the object's colors on damp paper woven from horizontal and vertical fibers: they blend into each other, farther along the fibers than across them, and dark ones creep into lighter ones, farthest along two rows of fibers in four, which leaves a regular grid of threads. A later Transform effect carries the fibers when it moves the art once. What the object leaves open within its bounds flows in as white, and its coverage is kept. Original visual approximation; chosen VectorCraft ranges and defaults.",
            json!({"fiberLength": 15.0, "brightness": 60.0, "contrast": 80.0}),
        ),
        r(
            "stylize.glowingEdges",
            "Glowing Edges…",
            STYLIZE,
            "{edgeWidth: pt 1..14 (2), edgeBrightness: 0..20 (6), smoothness: pt 1..15 (5; smaller details are left out)} draws a line where red, green or blue changes, in the channels that change and as bright as they change times half of edgeBrightness, on black. A shape's outline is an edge against the white beside it within the object's bounds; the bounds themselves are not one, so a picture has no line along its border. The object keeps its shape",
            json!({"edgeWidth": 2.0, "edgeBrightness": 6.0, "smoothness": 5.0}),
        ),
        r(
            "pixelate.colorHalftone",
            "Color Halftone…",
            PIXELATE,
            "{maxRadius: px 4..127 (8; the radius of a dot at full strength, which fills its square cell, in pixels of the Document Raster Effects resolution), channel1: screen angle deg -360..360 (108), channel2: deg -360..360 (162), channel3: deg -360..360 (90), channel4: deg -360..360 (45)} The effect screens cyan, magenta and yellow ink (channels 1 to 3; CMYK mode adds black as channel 4) at their angles into dots whose area follows the cell's mean ink coverage.",
            json!({"maxRadius": 8.0, "channel1": 108.0, "channel2": 162.0, "channel3": 90.0, "channel4": 45.0}),
        ),
        r(
            "pixelate.crystallize",
            "Crystallize…",
            PIXELATE,
            "{cellSize: pt 3..300 (10)} redraws the object as polygon crystals of solid color around random points about 0.7 cellSize apart. The object keeps its outline",
            json!({"cellSize": 10.0}),
        ),
        r(
            "pixelate.mezzotint",
            "Mezzotint…",
            PIXELATE,
            "{type: \"fineDots\"|\"mediumDots\"|\"grainyDots\"|\"coarseDots\"|\"shortLines\"|\"mediumLines\"|\"longLines\"|\"shortStrokes\"|\"mediumStrokes\"|\"longStrokes\" (\"fineDots\"), _textureBasis?: [a, b, c, d] (stored texture frame; four finite coefficients with a finite inverse)} turns each colour channel fully on or off against one random pattern of dots, lines or strokes: greys become black and white, colours fully saturated, and black and white areas get a scatter of the other. A later Transform effect carries the pattern when it moves the art once",
            json!({"type": "fineDots"}),
        ),
        r(
            "pixelate.pointillize",
            "Pointillize…",
            PIXELATE,
            "{cellSize: pt 3..300 (5)} redraws the object as closely packed, randomly placed dots about 0.9 cellSize across on a white canvas, each in the object's colour there with every channel a little off at random; the object keeps its outline",
            json!({"cellSize": 5.0}),
        ),
        r(
            "texture.craquelure",
            "Craquelure…",
            TEXTURE,
            "{crackSpacing: pt 2..100 (15; how far apart the cracks are), crackDepth: 0..10 (6; how deep the cracks are and how strong the relief is, 0 leaves the object as it is), crackBrightness: 0..10 (9; how light the bottoms of the cracks are), _textureBasis?: [a, b, c, d] (stored texture frame; four finite coefficients with a finite inverse)} paints the object on cracked relief plaster lit from the top of the page, where light tones stand higher than dark ones; specks and thin lines become as bright as the art around them, in their own hue. A later Transform effect carries the cracks and the light when it moves the art once",
            json!({"crackSpacing": 15.0, "crackDepth": 6.0, "crackBrightness": 9.0}),
        ),
        r(
            "texture.grain",
            "Grain…",
            TEXTURE,
            "{intensity: 0..100 (40), contrast: 0..100 (50; the image's contrast, 50 leaves it as it is), grainType: \"regular\"|\"soft\"|\"sprinkles\"|\"clumped\"|\"contrasty\"|\"enlarged\"|\"stippled\"|\"horizontal\"|\"vertical\"|\"speckle\" (\"regular\"), _textureBasis?: [a, b, c, d] (stored texture frame; four finite coefficients with a finite inverse)} adds grain in 1 pt grains (2 pt Enlarged, clumps Clumped, streaks Horizontal and Vertical); Sprinkles and Stippled use the background colour, white. A later Transform effect carries the grain and its streaks when it moves the art once",
            json!({"intensity": 40.0, "contrast": 50.0, "grainType": "regular"}),
        ),
        r(
            "texture.mosaicTiles",
            "Mosaic Tiles…",
            TEXTURE,
            "{tileSize: pt 2..100 (12), groutWidth: pt 1..15 (3; the space between tiles), lightenGrout: 0..10 (9; how light the grout is), _scaled?: object (stored when the object is scaled with its effects: the tileSize and groutWidth that this took past their ranges, which are drawn up to there), _textureBasis?: [a, b, c, d] (stored texture frame; four finite coefficients with a finite inverse)} lays the object in rough-edged square tiles with sunken grout in darker tones of its colours between them, in relief lit from the top of the page. A later Transform effect carries the tiles and the light when it moves the art once",
            json!({"tileSize": 12.0, "groutWidth": 3.0, "lightenGrout": 9.0}),
        ),
        r(
            "texture.patchwork",
            "Patchwork…",
            TEXTURE,
            "{squareSize: pt 0..10 (4; the squares are 5 pt wider than this), relief: 0..25 (8; how strong the light and shade are), _scaled?: object (stored when the object is scaled with its effects: the squareSize that this took past its range, which is drawn up to there, in squares of 0.5 to 45 pt), _textureBasis?: [a, b, c, d] (stored texture frame; four finite coefficients with a finite inverse)} redraws the object in squares of the brightened colour around their centres, the brighter the higher, a little more or less at random, lit from the top of the page; the object keeps its outline, and squares there take in the white around it. A later Transform effect carries the squares and the light when it moves the art once",
            json!({"squareSize": 4.0, "relief": 8.0}),
        ),
        r(
            "texture.stainedGlass",
            "Stained Glass…",
            TEXTURE,
            "{cellSize: pt 2..50 (10), borderThickness: 1..20 (4; the lead between the panes and along the object's bounds, 0.8 pt wide per step up to 0.7 of the distance between panes, in the foreground color: black), lightIntensity: 0..10 (3; a light behind the object's center, fading out towards its sides), _textureBasis?: [a, b, c, d] (stored texture frame; four finite coefficients with a finite inverse)} redraws the object as single-colored panes 2 cellSize + 2 pt apart. A later Transform effect carries the panes, and not the lead along the object's bounds, when it moves the art once. The object keeps its outline",
            json!({"cellSize": 10.0, "borderThickness": 4.0, "lightIntensity": 3.0}),
        ),
        r(
            "texture.texturizer",
            "Texturizer…",
            TEXTURE,
            "{texture: \"brick\"|\"burlap\"|\"canvas\"|\"sandstone\"|\"loaded\" (\"canvas\"; \"loaded\" draws the image in textureImage and draws Canvas when there is none; the others are surfaces made in code), textureImage?: {path} | {name?, dataBase64} | string (Load Texture…: an image file that File › Place reads, within the renderer's pixel allowance, stored as its gray levels in a grayscale PNG in base64; a file sets texture to \"loaded\" unless texture is given, and the stored string, as effect.list gives it, is kept as it is), scaling: % 50..200 (100), relief: 0..50 (4), lightDirection: \"bottom\"|\"bottomLeft\"|\"left\"|\"topLeft\"|\"top\"|\"topRight\"|\"right\"|\"bottomRight\" (\"top\"), invert: bool (false; turns the surface's heights over), _textureBasis?: [a, b, c, d] (stored texture frame; four finite coefficients with a finite inverse)} paints the object on a surface in relief. A loaded texture lies one image pixel per point at 100 %, centered on the object's center and repeated; each pixel's luma is the surface's height, from 0 for black to 1 pt for white, and a transparent pixel counts as middle gray. A later Transform effect carries the surface when it moves the art once",
            json!({"texture": "canvas", "scaling": 100.0, "relief": 4.0, "lightDirection": "top", "invert": false}),
        ),
        r(
            "video.deinterlace",
            "De-Interlace…",
            VIDEO,
            "{eliminate: \"odd\"|\"even\" (\"odd\"; which field lines are taken out), create: \"duplication\"|\"interpolation\" (\"duplication\"; a line taken out becomes a copy of the line above, or the average of the lines above and below; at an edge of the art's bounds, a copy of the line inside; the bounds of type include its layout box or frame, and those of art with a shadow or blur include the room for it), _textureBasis?: [a, b, c, d] (stored texture frame; four finite coefficients with a finite inverse)} the field lines are the rows of the document's raster grid (Document Raster Effects Settings › Resolution), numbered from 1 at the top of the page. A later Transform effect that moves the art once turns the lines about the object's center; when they end up parallel to the rows or columns of the raster grid, they move to the nearest ones",
            json!({"eliminate": "odd", "create": "duplication"}),
        ),
        r(
            "video.ntscColors",
            "NTSC Colors",
            VIDEO,
            "{} darkens colors too saturated for a television signal, keeping their hue, until the signal can carry them: pure red turns to 181 of 255 and pure green to 210",
            json!({}),
        ),
    ];
    v.extend([
        g(
            "adjust.brightnessContrast",
            "Brightness/Contrast…",
            ADJUST,
            "{brightness: -100..100 (0; bends the tones, black and white stay), contrast: -100..100 (0)} recolours the object's fills, strokes, type, meshes and embedded images (each colour keeps its model)",
            json!({"brightness": 0.0, "contrast": 0.0}),
        ),
        g(
            "adjust.curves",
            "Curves…",
            ADJUST,
            "{points: \"x,y x,y …\" or [[x, y], …] (input, output 0..255; a smooth monotone curve through them, flat past the ends; \"0,0 128,128 255,255\"), channel: \"rgb\"|\"red\"|\"green\"|\"blue\" (\"rgb\")} recolours as Brightness/Contrast does",
            json!({"points": "0,0 128,128 255,255", "channel": "rgb"}),
        ),
        g(
            "adjust.hueSaturation",
            "Hue/Saturation…",
            ADJUST,
            "{hue: deg -360..360 (0), saturation: -100..100 (0), lightness: -100..100 (0), colorize: bool (false; true: every colour takes hue `hue` (0..360) at saturation (100 + saturation) / 2 %)} recolours as Brightness/Contrast does",
            json!({"hue": 0.0, "saturation": 0.0, "lightness": 0.0, "colorize": false}),
        ),
        g(
            "adjust.levels",
            "Levels…",
            ADJUST,
            "{inputBlack: 0..255 (0), inputWhite: 0..255 (255), gamma: 0.1..10 (1; above 1 lightens the midtones), outputBlack: 0..255 (0), outputWhite: 0..255 (255), channel: \"rgb\"|\"red\"|\"green\"|\"blue\" (\"rgb\")} recolours as Brightness/Contrast does",
            json!({"inputBlack": 0.0, "inputWhite": 255.0, "gamma": 1.0, "outputBlack": 0.0, "outputWhite": 255.0, "channel": "rgb"}),
        ),
        g(
            "adjust.shiftToColor",
            "Shift to Color…",
            ADJUST,
            "{color: \"#rrggbb\" (\"#ff8000\"), amount: 0..100 % (50), preserveLightness: bool (true: colours take the target's hue and saturation and keep their lightness; false: they mix with it)} recolours as Brightness/Contrast does",
            json!({"color": "#ff8000", "amount": 50.0, "preserveLightness": true}),
        ),
        g(
            "adjust.temperatureTint",
            "Temperature/Tint…",
            ADJUST,
            "{temperature: -100..100 (0; -100 cooler, 100 warmer), tint: -100..100 (0; -100 greener, 100 more magenta)} recolours as Brightness/Contrast does",
            json!({"temperature": 0.0, "tint": 0.0}),
        ),
    ]);
    for (suffix, label) in WARP_STYLES {
        let id: &'static str = match suffix {
            "arc" => "warp.arc",
            "arcLower" => "warp.arcLower",
            "arcUpper" => "warp.arcUpper",
            "arch" => "warp.arch",
            "bulge" => "warp.bulge",
            "shellLower" => "warp.shellLower",
            "shellUpper" => "warp.shellUpper",
            "flag" => "warp.flag",
            "wave" => "warp.wave",
            "fish" => "warp.fish",
            "rise" => "warp.rise",
            "fisheye" => "warp.fisheye",
            "inflate" => "warp.inflate",
            "squeeze" => "warp.squeeze",
            _ => "warp.twist",
        };
        v.push(g(id, label, WARP, WARP_DOC, json!({"bend": 50.0, "horizontal": 0.0, "vertical": 0.0, "orientation": "horizontal"})));
    }
    for (id, label, _) in PATHFINDER_EFFECTS {
        if id == "pathfinder.softMix" {
            v.push(g(id, label, PATHFINDER, crate::group::SOFT_MIX_PARAMS_DOC, json!({"mixingRate": 50.0})));
        } else {
            // No dialog defaults, so the Effect menu applies it directly; effect.apply fills its
            // Pathfinder Options in.
            v.push(g(id, label, PATHFINDER, crate::group::PATHFINDER_PARAMS_DOC, json!({})));
        }
    }
    v.extend(crate::addons::color::catalog());
    v.extend(crate::addons::halftone::catalog());
    v.extend(crate::addons::path::catalog());
    v.push(g(TRAP, "Trap…", PATHFINDER, trap::EFFECT_PARAMS_DOC, trap::effect_defaults()));
    v.push(g(
        CROP_MARKS,
        "Crop Marks",
        &["Effect"],
        "{style?: \"roman\"|\"japanese\" (default: the japaneseCropMarks preference when applied)} trim marks in [Registration] around the object's bounds, following it; listed before a Transform effect that makes copies, around each copy with that copy's transformation, and listed after it, around all the copies",
        json!({}),
    ));
    v.push(r(
        RASTERIZE,
        "Rasterize…",
        &["Effect"],
        "{colorModel: \"document\" (the document's mode, RGB or CMYK)|\"grayscale\"|\"bitmap\" (\"document\"), useDocumentResolution: bool (true: Document Raster Effects Settings › Resolution), resolution: ppi 1..2400 (72; with useDocumentResolution false), background: \"white\"|\"transparent\" (\"transparent\"), antiAlias: \"none\"|\"art\"|\"type\" (\"art\"; none: hard edges), clippingMask: bool (false; the image clipped to the art's outline), addAround: pt 0..1000 (0; room around the art)} draws the object as an image of square pixels over its bounds and the room around them, leaving its paths, type and other art as they are; when it is the only raster effect in the object's own list and the image is at most 64 million pixels and 32,768 pixels per side, Expand Appearance makes an image as Object › Rasterize does (in RGB where that makes a CMYK image), with the raster effects of the object's fills and strokes in it",
        json!({"colorModel": "document", "useDocumentResolution": true, "resolution": 72.0, "background": "transparent", "antiAlias": "art", "clippingMask": false, "addAround": 0.0}),
    ));
    v.push(r(
        crate::SVG_FILTER,
        "SVG Filter",
        &["Effect", "SVG Filters"],
        "{name: string (the filter's id), xml: string (one SVG <filter> element with an id and 1..64 primitives, at most 64 KB without its images, whose data URLs take at most 1 MB together), scale: number 0.001..1000 (1; points per unit of the filter's user space), origin: [x, y] pt ([0, 0]; where the filter's user space starts in the document), axes?: [a, b, c, d] (absent or [1, 0, 0, 1]: the document's axes, and not null; the document directions of one unit along the filter's x axis [a, b] and y axis [c, d] before scale, each -1000..1000, with a·d - b·c at least 0.001 from 0; a turned, skewed or unevenly scaled user space, as SVG import gives a filtered element under a rotate, skew or uneven scale; the filter's offsets, blurs and region run along these axes; moving, turning or skewing the object moves origin and leaves axes; each copy that the object's own Transform effect with copies makes draws a filter listed before that effect in a user space moved, turned, reflected and scaled with the copy)} runs the SVG filter on the object's pixels, its lengths in points times scale, at the Document Raster Effects resolution or finer; svgFilter.apply applies one of the document's filters (svgFilter.list)",
        json!({"scale": 1.0, "origin": [0.0, 0.0]}),
    ));
    v
}

/// The catalogue built once, indexed by id (lookups run per effect per rendered frame).
pub(crate) fn catalog_index() -> &'static std::collections::HashMap<&'static str, EffectInfo> {
    static INDEX: std::sync::OnceLock<std::collections::HashMap<&'static str, EffectInfo>> = std::sync::OnceLock::new();
    INDEX.get_or_init(|| effect_catalog().into_iter().map(|e| (e.id, e)).collect())
}

/// The id and menu label of built-in effect `id`, as the catalog holds them (no plug-in
/// effects).
pub fn built_in_effect(id: &str) -> Option<(&'static str, &'static str)> {
    catalog_index().get(id).map(|e| (e.id, e.label))
}

/// Catalogue entry for `id` (built-in, or an installed plug-in effect).
pub fn effect_info(id: &str) -> Option<EffectInfo> {
    catalog_index().get(id).cloned().or_else(|| plugin_info(id))
}

/// The catalogue entry of the installed effect plug-in with effect id `id` (`plugin.<id>`).
pub(crate) fn plugin_info(id: &str) -> Option<EffectInfo> {
    use vectorcraft_plugins::registry::intern;
    let p = vectorcraft_plugins::effect::installed(id)?;
    let m = p.manifest();
    let dots = if m.params.is_empty() || m.name.ends_with('…') { "" } else { "…" };
    Some(EffectInfo {
        id: intern(id),
        label: intern(&format!("{}{dots}", m.name)),
        menu: PLUGINS,
        params: intern(&m.params_doc()),
        defaults: Value::Object(m.defaults()),
        raster: false,
        lengths: Lengths::default(),
    })
}

/// The installed effect plug-ins as catalogue entries (Effect › Plug-ins), by plug-in id.
pub fn plugin_effects() -> Vec<EffectInfo> {
    vectorcraft_plugins::registry::list().iter().filter_map(|p| plugin_info(&vectorcraft_plugins::effect::effect_id(p.id()))).collect()
}
