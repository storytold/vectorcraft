# Expanded art keeps its knockout, its shadows and its random brushes

Expand Appearance, Object > Expand and Outline Stroke keep the look of a path in a knockout group whose fill or stroke has an opacity below 100%: the members of the group under it still show through.

Expand and Release of a blend that Offset Path, Transform, Zig Zag or another geometry effect changes turn its Knockout Group off, because the canvas draws the steps of such a blend without a knockout.

When a Transform effect copies an object with a Drop Shadow, each expanded copy of a path, a compound path, type, an image or a symbol instance has a shadow of its own, so it still falls on the copies under it. The same applies to a shadow on a fill or stroke of a path, whether the Transform effect is on the object or on that fill or stroke. With a white background in Document Raster Effects Settings, the shadows stay in one image under all the copies, unless they all use Multiply, all use Darken or all use Color Burn.

A path with a random brush and Transform copies is expanded with the brush art that it had: the random values run along the path and then along its copies. A scatter brush with hue, saturation or brightness jitter draws every tile of an expanded pattern alike, as the other random settings do.

Expand Appearance and Object > Expand keep Transform copies on one path when a later geometry effect reshapes them together. This includes effects on a painted fill or stroke. The copies of a member that is expanded on its own also stay on one path when a group around it has such an effect, a Pathfinder effect or Vector Bevel, or is a compound shape. A subsequent Transform can still make separate copies of the reshaped path.
