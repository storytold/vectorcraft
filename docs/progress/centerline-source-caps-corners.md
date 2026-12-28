# Centerline source caps and corners

Centerline recovers square free ends and sharp joins when the source mask supplies enough straight boundary evidence. Sharp corners on closed rings are included. Rounded rings retain their curved joins.

A branch whose end caps match remains one editable stroke. A branch with different free-end caps can become two adjoining strokes at a verified straight, constant-width seam. Both keep the source paint and share one Undo step, and with `variableWidth` on they also keep the width profile. Mixed caps require a visible, opaque solid source fill; unsupported paint, an unclassified opposite end, or insufficient seam clearance refuses the edit before changing the document.

With `variableWidth` on, open tapered strokes keep their varying width profiles. By default `variableWidth` is off: each stroke has one uniform width and no profile, and its recovered ends are placed so that the stroke ends at the source's faces. A narrow end is not shortened past a bend, so there the wider uniform stroke can reach past the face. A branch that joins a junction uses the cap of its free end at both ends. Closed rings remain closed, and variable-width rings remain unsupported. Source-boundary probing shares a bounded mask-probe budget and cancellation checks with the extraction. Arbitrary filled outlines still cannot be reconstructed exactly.
