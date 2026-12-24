# Shape Builder regions at a path's own crossings

A closed path that crosses itself has a Shape Builder region on each side of its own outline: a five-pointed star drawn in one stroke has six. A merge or an Alt-drag takes only the regions it touches, and the path's lines outside them stay where they were drawn (#12847). What is left is divided by the same lines, so one region after another can be taken. Alt-clicking one edge, such as the loop of a curve that crosses itself, deletes that edge alone. `shapeBuilder.regions` lists the same regions.
