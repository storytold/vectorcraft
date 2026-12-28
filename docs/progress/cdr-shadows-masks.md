Live drop shadows of `.cdr` drawings of version 13 and later open as the Drop Shadow effect of the
object that casts them, with their offset, opacity, color, blend mode and blur. A shadow that falls
away from its object, or that the effect can't draw, is left out with a warning. The groups and masks
count toward what a saved document may hold, and those past it are left out with a warning.

A transparency of a shape that a gray picture grades opens as an editable opacity mask filled with
that picture. Tests are in `crates/import/src/cdr/effects.rs`.
