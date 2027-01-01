In a group that Flatten Transparency makes flat, opaque paths that no transparent object above them touches can stay whole paths.
Paths that touch each other where one clipping path cuts them are divided into regions, also where no transparency touches them.
The Raster/Vector Balance counts the regions of each area of transparent objects whose bounds meet, and rasterizes only the areas
with more regions than it allows. Areas that lie apart become images of their own, unless those images would overlap or the group would have more than 256 of them,
or fewer when it has more than 16,384 shapes. Areas near each other then share an image. The same goes for printing with a flattener
preset and for PDF 1.3, PDF/X-1a, PDF/X-3 and EPS export. In Flattener Preview, Rasterized Complex Regions highlights the areas
that the balance rasterizes. All Rasterized Regions highlights every image, including ordinary images of opacity masks.
At a balance of 0 a group is still one image.

Which groups keep paths whole, how near two areas have to be to share an image, and the most images that one group gets are VectorCraft's own rules. Photos, meshes and pattern fills in such a group still become images where nothing transparent touches them.
