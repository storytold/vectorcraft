# Overprints of symbol instances that recolor their art

An overprinting fill or stroke in a symbol's art overprints or knocks out by the color that each instance draws it in. Overprint Preview, Separations Preview, printed separations and composite print with Overprints set to Simulate all do this.

- It applies to an instance that changes the fill or stroke of its art, stains it, or takes its color from a Repeater, also inside another symbol.
- With Discard White Overprint on, a white that the instance gives knocks out, and another color that it gives to white art overprints. A white tint of a spot ink overprints.
- A fill or stroke with a blend mode of its own keeps that mode. A stroke with a brush that has art of its own goes by the colors that the stroke gives that art.
- In composite print with simulated overprints and in printed separations it also applies to instances in the art of a Scatter brush.
- In printed separations, a member of a knockout group in a symbol hides the members below it on every plate, in the color that the instance gives it, also in the art of a Scatter brush.
- A stroke with a Scatter brush that is itself a member of a knockout group does not hide the members below it on the plates where its overprinting art has no ink.
- In Separations Preview, all uses of a symbol share one preparation of its art. When one use is in a knockout group, a recolored instance inside that symbol can change the inks below the other uses in groups that have a blend mode.
- Printed separations warn when the recolored symbols hold more objects, or lie deeper, than they can place. Overprints in those symbols can then be wrong.
- In Overprint Preview, objects that a Repeater colors directly, without a symbol, still go by their original color.
