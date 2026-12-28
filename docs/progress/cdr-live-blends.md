Blends of `.cdr` drawings of version 9 and later open as live blends (Object › Blend). The key objects
stay editable, and the blend keeps its step count and path. If the path cannot be used, the blend
stays live with its steps in a straight line and a warning. Accelerations become easing and color
shift, approximated with a warning. Turns and hue sweeps are dropped with a warning.

A chain with different settings opens as separate blends with a hidden copy of the shared object.
If the shared object cannot be copied, the steps above it are left out with a warning. A lock on
the steps alone is dropped with a warning. A blend nested too deep for a document gives its objects
back without that hidden copy. Blends, their copies and their paths count toward what a saved
document may hold, so an imported drawing opens again after it is saved. Tests are in `crates/import/src/cdr/blends.rs`.
