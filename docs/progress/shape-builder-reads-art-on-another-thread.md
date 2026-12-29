# Shape Builder, Live Paint and Fill Area read large art on another thread

Hovering, clicking or dragging with the Shape Builder over a selection of more than 128 path segments, or over art clipped by type, a group or a path with an effect, no longer holds the window while the paths are cut to their clipping masks. The thread that builds the region map now reads the art as well, and Escape drops a gesture that waits for it. The merge works out where the merged shape goes and what stays of clipped strokes on the other thread too. The Live Paint Bucket's hover over selected paths and the Fill Area hover do the same. An edit elsewhere in the document keeps the map without reading the art again.

Members of a clip group inside a Live Paint or Shaper group that stay when another part is edited are kept in one copy of the clip group, so its stroke and shadow paint once, and a clipped member that did not change stays clipped.

Shared Points no longer moves an anchor or an edge that a clipping mask hides. A preview that moves only handles of locked paths refuses the same parameters as the command. A blend scaled so far down that its spine has no length counts its steps from the distance between its keys. The Curvature tool keeps the current point of a path that was reversed, turned by 180 degrees and scaled.
