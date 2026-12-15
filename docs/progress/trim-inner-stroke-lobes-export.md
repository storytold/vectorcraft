Trim Inner Stroke Lobes on Tight Curves now uses the same document-space lobe cutoff on the canvas and in exports. Fine rendering tolerances still govern curve fitting and profile sampling.

Cropped PDF and metafile exports retain raster-effect padding that reaches a selected page. PDF 1.3 and EPS also keep the edges of images created by the transparency flattener. SVG reports a fallback when it writes affected artwork, including compound paths, clipping outlines, and images that contain baked geometry or rasterized child masks. SVG that keeps type as text writes ordinary character strokes with their lobes and warns. Exporting type as outlines preserves the trimmed appearance.

DXF, DWG, and metafile exports use their own artboard selection and clipping rules when trimming is enabled. Each drawing reports the fallbacks in the artwork it writes.
