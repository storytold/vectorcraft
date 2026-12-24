Pointillize, Mezzotint, Craquelure, Mosaic Tiles and Patchwork keep the object's outline. Mezzotint sets every channel
against one random pattern, so grays turn black and white and colors turn fully saturated. Pointillize packs its dots
close together on white, each dot a little off the object's color. Craquelure and Mosaic Tiles paint the object on a
raised surface with cracks or grout sunk into it, and Patchwork fills squares with the color around their centers, the
brighter the higher. The help page describes these looks
([Summary of effects](https://helpx.adobe.com/illustrator/using/summary-effects.html)). The light from the top of the
page, the ranges, and the sizes are VectorCraft's own: grout as wide as Grout Width in points, and squares 5 pt wider
than Square Size. Scale Strokes & Effects takes the tiles, their grout and the squares past the ranges in the effects'
descriptions, by as much as the object is scaled, and the squares to 0.5 pt and 45 pt at most
(`crates/effects/src/pixel/tests_plaster.rs`).
