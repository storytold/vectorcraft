/// The output size, scaled down to fit `maximum` on its larger side.
pub(crate) fn limit([width, height]: [u32; 2], maximum: Option<u32>) -> (u32, u32) {
    match maximum {
        Some(maximum) if width.max(height) > maximum => {
            let scale = f64::from(maximum.max(1)) / f64::from(width.max(height));
            (((f64::from(width) * scale).round() as u32).max(1), ((f64::from(height) * scale).round() as u32).max(1))
        }
        _ => (width, height),
    }
}
