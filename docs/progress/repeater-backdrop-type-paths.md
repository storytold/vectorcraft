Repeater copies apply sampled color to painted type paths. Separation placement counts patterns drawn by type paths, and PDF knockout checks use the sampled paint on symbol copies.

Repeat expansion preserves placed backdrop samples and the drawing order of nested Repeaters. Stored symbol and mask text wraps around the refreshed outlines. Shape Pathfinder keeps member edits within the same Repeater boundary. Separation placement counts symbol override paints and raised Intertwine copies, and measures inline symbol dependencies in batches.

Nested copies expand directly in their generated subtrees and keep their samples through unrelated layer edits. The initial Text Wrap pass and later backdrop refreshes share a work budget. Separation placement measures overridden copies one at a time, reuses structural depth cutoffs, and remeasures overridden symbol users when it changes their source definition.

Nested Repeats keep their spacing during expansion of sampled symbols. Stored pattern text wraps across the whole tile when a sample changes. PDF knockout brush checks share work across solid sample shades.
