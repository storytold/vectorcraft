# SVG warnings about lost shadow blending, and warnings in SVG Source

SVG export warns when an object in a group with a drop shadow or outer glow has a blend mode, because the file draws the object over the shadow or glow without that blend mode. It gives the same warning as before for a fill or stroke with a blend mode and a shadow of its own, now also where nothing else is below the object.

`document.svgSource` returns `warnings`, a list of what the source does not keep of the drawing. The SVG Source panel shows them under the source in the language of the app, and they change with the document.
