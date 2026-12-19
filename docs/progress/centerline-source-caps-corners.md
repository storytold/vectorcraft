# Centerline source caps and corners

Centerline recovers square free ends and sharp joins when the source mask supplies enough straight boundary evidence. Sharp corners on closed rings are included. Rounded rings retain their curved joins.

A branch whose end caps match remains one editable stroke. A branch with different free-end caps can become two adjoining strokes at a verified straight, constant-width seam. Both keep the source paint and width profile and share one Undo step. Mixed caps require an opaque solid source fill; unsupported paint, an unclassified opposite end, or insufficient seam clearance refuses the edit before changing the document.

Open tapered strokes keep their varying width profiles. Closed rings remain closed, and variable-width rings remain unsupported. Source-boundary probing shares a bounded mask-probe budget and cancellation checks with the extraction. Arbitrary filled outlines still cannot be reconstructed exactly.
