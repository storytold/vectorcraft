/// One separable pass in source texels, after resolving size, pixel ratio and tiling.
#[derive(Clone, Copy)]
pub(super) struct BlurAxis {
    pub reach: f32,
    pub horizontal: bool,
    pub tile: bool,
}
