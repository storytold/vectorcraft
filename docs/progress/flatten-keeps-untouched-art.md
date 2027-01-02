In a group that Flatten Transparency makes flat, opaque paths that no transparent object above them touches can stay whole paths.
An image under such a path leaves the path out, also in the art of a symbol instance, blend, envelope or repeat. In the art of a
placed document the image shows the path too.
Paths that touch each other where one clipping path cuts them are divided into regions, also where no transparency touches them.
The Raster/Vector Balance counts the regions of each area of transparent objects whose bounds meet, and rasterizes only the areas
with more regions than it allows. Areas that lie apart become images of their own, unless those images would overlap or the group would have more than 256 of them,
or fewer when it has more than 16,384 shapes. Areas near each other then share an image. The same goes for printing with a flattener
preset and for PDF 1.3, PDF/X-1a, PDF/X-3 and EPS export. In Flattener Preview, Rasterized Complex Regions highlights the areas
that the balance rasterizes. All Rasterized Regions highlights every image, including ordinary images of opacity masks.
At a balance of 0 a group is still one image.

At a balance of 100 no number of regions turns an area into an image, but an area whose regions can't be made still becomes one.
The areas that reach the most objects become images first, so other areas can become images with it. The opaque paths apart from
these images stay whole. When the group can't be divided that way, as with Clip Complex Regions on or when paths that
touch each other along a clipping path can't be divided into regions, and the regions of all its art can't be made either, the whole group becomes one image, with its opaque paths. Rasterized Complex Regions highlights these images too.

An image that prints with spot plates keeps them when at most 28 spot inks print in it. Inks that its objects use only outside
the image do not count. An image in which more than 28 spot inks print, or whose objects use more than 128, prints by the color it
shows, with a warning.

Which groups keep paths whole, how near two areas have to be to share an image, and the most images that one group gets are VectorCraft's own rules. Photos, meshes and pattern fills in such a group still become images where nothing transparent touches them.
