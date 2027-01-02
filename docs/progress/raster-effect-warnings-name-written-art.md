# Raster effect warnings name the art that the file holds

The warnings of an export or a print job about raster effects count only the art that it writes. An image that one instance of a symbol lost, or that had no room for one instance, counts where that instance prints, and not where another instance of the symbol shows the same object. Objects of the document and of placed files that share an id are told apart. A file format without opacity masks, such as SVG Tiny, has no warning about a symbol that only an omitted mask shows, also in placed files, in groups whose fill alone is rasterized and on rasterized objects. A warning about a reduced resolution names the placed file of the object after its id and name, such as `object 7 (Logo) [map.ai]`.

The warning about lost blend modes looks for a blurred clipping path under the Inner Glow of a group, and finds the images of art that replaces the art of a placed file.
