use super::options::flatten;
use super::presets::{presets_delete, presets_export, presets_import, presets_list, presets_save};
use super::report::preview;
use super::{CommandSpec, always, cmd, has_doc};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "object.flattenTransparency",
            "Flatten Transparency…",
            ["Object"],
            None,
            "{preset?: \"high\"|\"medium\"|\"low\" or a saved preset's name (see flattener.presets.list; default medium), balance?: 0..100 (raster/vector balance; 0 rasterizes everything), lineArtPpi?: 1..2400, gradientPpi?: 1..2400 (areas only gradients and meshes reach; an image larger than 64 Mpx or 32,768 px a side is made at a lower resolution), textToOutlines? (type on a perspective plane is outlined as drawn on the plane; type in a clipping path clips by its flat glyph outlines alone, and what a clipping path of type paints becomes art of its group), strokesToOutlines?, clipComplexRegions? (clip images to the region outlines, else rectangles), antiAlias?, preserveAlpha? (composite over nothing instead of white; when placing Repeat sources, overlapping selected artwork on separate layers can retain alpha so each layer can still show independently, but artwork that blends in a mode other than Normal is flattened with the artwork it overlaps in lower layers that print, show and are templates alike), preserveOverprints? (areas showing one paint keep its colour and overprint, regions with art in a spot ink stay in tints of its swatch, with the process inks it mixes with in a CMYK document, and a grayscale or 1-bit image whose pixels decode with none see-through, colorized with an overprinting solid color (not a white Discard White Overprint knocks out), visible, outside knockout and clip groups and reached by no other transparency (an opaque colorized image with see-through pixels included) and no other art outside template layers that can print on its plates, stays in that color, made opaque (the canvas still shows the art below its white pixels while Overprint Preview is off), unless preserveAlpha is on or it would be larger than PDF export writes (2 GiB, or 512 MiB in the web app, at one byte a pixel for each process and spot ink for a Registration color with at most 32 such inks, else four); false clears overprints), options?: {the same keys}, ids?|id? (default: the selection, with a layer targeted in the Layers panel while all of its art is selected; a layer or sublayer with opacity, a blend mode, an opacity mask, raster effects or see-through fills or strokes of its own is flattened with them as one object, and the layer keeps the flat art without them (flat art made with an object of another layer that prints, shows and is a template alike can take that object's place), unless it is a template, is at 0% opacity, has only art that paints nothing, or holds visible locked art (in groups too) or a visible sublayer that is at 0% opacity or differs from it in Print or Template; any other layer stands for the art in it and in its sublayers), trimInnerStrokeLobes?: bool (default: the General preference; the value used joins the journal entry)} overlapping transparent objects become one group of flat-colour regions (CMYK colours composited ink by ink in CMYK documents), regions where one non-dithered linear or radial gradient is the only art without a flat color can stay gradient-filled (up to 256 stops within 1/255 at sample points, Normal/Multiply/Screen/Exclusion contributors only, no clip group or clipping layer whose clipping path has a fill or stroke, unless that path is type or paints a brush stroke, no differing hard endpoint padding or spread expansion exceeding output limits), plus an image where other gradients, meshes, patterns, images, masks or raster effects reach (only where a clip group's or clipping layer's clipping path shows them, over its fill; transparent objects such a path hides entirely are removed); placed documents flatten as the art they show, without the fills and strokes of their own, which are not drawn (image pixel alpha alone does not count); objects without transparency stay, and guides and art at 0% opacity do not count as transparency, unless that art is in a knockout group, a live object, a group or layer with effects or one whose own fill or stroke paints it, or has text wrap options in a group or is in a group with them; a clipping layer whose clipping path paints with transparency flattens as a clip group does and stops clipping when the path and all visible art in the layer are targets, unless an object in it is locked or a visible sublayer is a template or prints differently (its hidden objects and paths made into guides stay, in a clip group of their own above the flat art, but not the hidden parts of live objects); with textToOutlines or strokesToOutlines, a placed document outside a clipping path whose visible art holds type, or strokes that only groups and layers hold (with strokesToOutlines alone, not one inside an envelope, blend, Repeat or other live object that is flattened as a whole), becomes editable art in the same place, its type outlined in the fonts the file carries and symbol instances and placed documents in it that hold such type or strokes taken apart too (one without them, or whose file can't be read, stays linked, and a symbol instance in that art that is in perspective or has effects on its fills or strokes stays as it is when its symbol or opacity mask holds a placed document); the own fills and strokes of a group or layer around strokes to outline, or around an object taken apart here, become paths among its members first, so they do not paint the new shapes; where they can't (such as under an effect that reshapes the members), they paint those too, with a warning; when textToOutlines changes selected source text outside a clipping path in a Radial Repeat, Grid Repeat, or Repeater, the command replaces the Repeat with placed copies and outlines the selected text in each copy; if that Repeat contains a threaded frame, the command fails before changing the document, and if the copies it places come to more than 4,000,000 objects, it fails and changes nothing; elsewhere, a threaded frame that is outlined or flattened leaves its thread with the text it shows; the command retries failed outlines without 0% opacity stroke rows if neither the rows nor the object has visible effects, no visible fill or stroke has a visible plug-in effect, and leaving the rows out keeps the stroke a visible fill's Outline Stroke effect outlines with. It ignores failed outlines during compositing when strokesToOutlines is off and the object is at 0% opacity with a parent that is not a knockout group, or an enclosing group or layer is at 0% opacity with a parent that is not a knockout group, also when only an object inside the group is selected. Otherwise, it fails and changes nothing if a stroke is too complex to outline in transparent or overlapping art it flattens, or in visible art it keeps as an object with strokesToOutlines on (a hidden object keeps its strokes if outlining fails). It also fails and changes nothing if the blends, envelopes, repeats and symbol instances it takes apart make too many objects and one of them that shows, or a blend, envelope or repeat that clips visible art it flattens (a hidden clipping path included), cannot be drawn. The objects it flattens take from that limit from back to front, each with the live clipping paths inside it, then the live clipping paths of the groups and layers around those objects. Art at 0% opacity that knocks nothing out, and the clipping paths in it and only around it, take from a second limit of the same size instead, and so does the live clipping path of a group or layer that shows no other art; a hidden one takes nothing when all the other art there is hidden too. Neither rule applies when a fill or stroke of that group or layer, or of one around it, paints its region. It also fails and changes nothing if a geometry effect that shows in art it flattens can't be applied in full (a live-effect plug-in fails, is missing or is off, as in Safe Mode, or a result passes VectorCraft's limits), clipping paths around that art included, and so do textToOutlines for such an effect on type on a perspective plane or in a clipping path and strokesToOutlines for one on a path whose strokes it outlines → {ids, rasterized: images made, vector: regions made, options, warning?: art in a spot ink went into process inks (in an image, where it meets another spot ink, where an RGB document mixes it with other colors, or in a blend mode other than Normal, Multiply, Darken and Color Burn), a stroke outline was too complex to trim, an image in the art couldn't be decoded, a Rasterize image was made at the resolution of the drawing around it, as object.rasterize says, a contour gradient was drawn with its first color stop or at a lower resolution, the document flattened had more than 30 bristle brush strokes, the flattened art lost text wrap options because wrapping text around it would take too much work, art of a placed document taken apart nested too deep and was merged, or a placed document can still hold type or strokes with an outline option on, because a file can't be read or a symbol instance in the art stays as it is (also when nothing changes), joined by \"; \", warningDetails?: the same warnings as separate strings}",
            has_doc,
            flatten
        ),
        cmd!(
            query "flattener.presets.list",
            "Transparency Flattener Presets",
            [],
            None,
            "{} → {presets: [{name, builtIn, options}]} the built-in presets (High, Medium and Low Resolution), then the saved ones; any of these names works as `preset` wherever flattener options are taken",
            always,
            presets_list
        ),
        cmd!(
            query "flattener.presets.save",
            "Save Transparency Flattener Preset",
            [],
            None,
            "{name?: (default: a new \"Flattener Preset N\"), newName?: rename it, preset?: the preset to start from (default: the saved preset `name`, else medium), …options (the flattener preset keys of object.flattenTransparency, at the top level or in `options`)} create or change a saved preset (built-in ones can't change) → {name, options, created}",
            always,
            presets_save
        ),
        cmd!(
            query "flattener.presets.delete",
            "Delete Transparency Flattener Preset",
            [],
            None,
            "{name} delete a saved preset (built-in ones stay) → {deleted: name}",
            always,
            presets_delete
        ),
        cmd!(
            query "flattener.presets.import",
            "Import Transparency Flattener Presets",
            [],
            None,
            "{path? | data?: file text | dataBase64?, replace?: false (replace saved presets of the same names; else the imported ones get a number)} add the presets of a .vcflattener file (as flattener.presets.export writes) to the saved ones → {imported: [names]}",
            always,
            presets_import
        ),
        cmd!(
            query "flattener.presets.export",
            "Export Transparency Flattener Presets",
            [],
            None,
            "{names?: [preset names, built-in ones too] (default: every saved preset), path?} write the presets as a .vcflattener file (JSON) → {path, count}; without path → {data: the file's text, count}",
            always,
            presets_export
        ),
        cmd!(
            query "flattener.preview",
            "Flattener Preview",
            [],
            None,
            "{highlight?: \"none\"|\"rasterizedRegions\" (areas the raster/vector balance rasterizes whole)|\"transparentObjects\"|\"allAffected\"|\"expandedPatterns\" (pattern art taking part)|\"outlinedStrokes\"|\"outlinedText\"|\"allRasterized\" (default none), overprints?: \"preserve\"|\"simulate\"|\"discard\" (simulate and discard flatten without preserveOverprints), preset?, …flattener preset options as object.flattenTransparency, ids?|id?: (layers as object.flattenTransparency takes them; default: the whole document without its template layers, each sublayer directly in a layer as one object, and each layer with transparency of its own as one object, or the objects in it when its art paints nothing; in a layer at the top of the document whose Isolate Blending or Knockout Group can change how its art looks, or with an effect that only reshapes its art, or whose own fills or strokes lose an overprint that shows (the fill or stroke is visible, has a paint and an opacity above 0%, and reaches art), the objects flattened together count as one object with the layer's id, and an object flattened by itself keeps its own id, while expandedPatterns lists a pattern of the layer's own with the layer's id; the art of a layer at the top of the document at 0% opacity is left out, and so are guides and other art at 0% opacity that object.flattenTransparency does not count as transparency), trimInnerStrokeLobes?: bool (default: the General preference)} what flattening would do, without changing anything → {highlight, regions: [{bounds: {x, y, width, height}, id?}] (the highlighted objects or areas; generated Repeat copies have bounds without an id; for transparentObjects and allAffected, a clipping layer that flattens with the paint of its clipping path is one object with the layer's id, and expandedPatterns, outlinedStrokes and outlinedText list the objects in it; a placed document whose file holds type or strokes that are outlined is listed itself; rasterizedRegions and allRasterized list areas, with bounds alone), counts: {transparentObjects, allAffected, expandedPatterns, outlinedStrokes, outlinedText, rasterizedRegions, allRasterized, vectorRegions}, options, warning?: a stroke outline was too complex to trim}. It fails with the error object.flattenTransparency gives when art it would flatten or outline is refused, art without transparency that textToOutlines or strokesToOutlines changes included, but not for a geometry effect that can't be applied in full: it reports on the art as the canvas draws it",
            has_doc,
            preview
        ),
    ]
}
