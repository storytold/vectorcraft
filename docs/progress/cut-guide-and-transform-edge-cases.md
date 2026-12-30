# Cut commands, guides and transforms in edge cases

Cut Path, Split and the cut commands keep the pieces of a clipping path or a blend key in one path. A transform that leaves a point of a path without a finite place is refused. Releasing guides is refused while guides are locked, and the Magic Wand leaves out guides that are locked or hidden. Setting the anchors that a plain path already has records no undo step. A slanted guide keeps its distance from the origin under a large transform.
