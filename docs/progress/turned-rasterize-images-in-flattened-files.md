# Turned Rasterize images in EPS and flattened PDF files

EPS, PDF 1.3, PDF/X-1a and PDF/X-3 files show the image of a Rasterize effect where the Transform effects listed after it put it, as the canvas does: turned, scaled, moved or copied. This also applies to pattern tiles and to groups with effects of their own outside symbols. The image has the resolution of its Rasterize effect.

The image is made before transparency is flattened. The files report a missing image in it, a blend mode that it loses, and an image that the size limit gives a lower resolution.

Object > Flatten Transparency and the Flattener Preview still make the image of the transformed path. So do these files for symbol instances that change colors, parts or stroke widths, for instances with geometry effects or in containers whose effects or paints use their paths, and for the art of a symbol, in all its instances, when a container in it needs the paths of members that Rasterize would turn into images. When a shared definition must stay live, a plain instance directly in the layers or in an ordinary group, layer or clipping group can still use the turned image, and so can a plain instance in the art of a symbol that such an instance shows. The layers and groups around the instance must have no visible effects, no fills or strokes of their own and no opacity mask. Other uses of that definition, such as inside blends, repeats, envelopes, pattern tiles or opacity masks, or by an instance with effects or an opacity mask of its own, keep the live art.

Tests: `crates/engine-tests-files/src/cmd/fileio/tests_eps.rs`.
