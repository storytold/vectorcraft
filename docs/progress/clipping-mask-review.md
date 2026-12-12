Clipping masks retain their identity through outline conversion, effect baking and nine-slice scaling. Native loading clears stale brush marks and follows the first definition of a repeated symbol name. Removing a mask releases its clip unless surviving parts or an explicitly identified conversion result retain its role. Immutable sibling passes reuse mask identities, hidden clipped images remain hidden, and shared SVG images retain their linked sources.

Conversions preserve the destination mask role through Pathfinder, compound paths, Rasterize, Vector Halftone, symbol link breaking and stencil bridges (including retained originals). Symbol creation refuses to replace a mask because instances have no clipping outline. Splitting a mask into a grid retains all its cells together as the replacement mask.

Converting a path to area text or text on a path transfers its clipping role to the new text object, so its parent keeps clipping. Converting ordinary clipped artwork leaves the mask unchanged.

Releasing a text-on-path mask to its path transfers the clipping role before removing the text. Other release modes retain the original mask identity, and releasing ordinary clipped artwork does not mark it as a mask.

Divide Objects Below keeps both pieces of a compound mask together as its explicitly marked replacement, preserving the full clipping region and its holes. Dividing ordinary clipped artwork leaves its mask in place.
The grouped pieces from Divide Objects Below and Split Into Grid retain a mask's own paint as well as its clipping region.

Live Paint conversion explicitly transfers a replaced clipping path's role to its new group, including when the original survives only in hidden source storage. Ordinary clipped artwork stays unmarked.
