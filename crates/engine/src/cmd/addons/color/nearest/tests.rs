//! Find Nearest Swatch.

use vectorcraft_color::{Color, Paint, Swatch};

#[test]
fn one_nearest_swatch_keeps_the_first_equal_distance() {
    let c = Color::from_hex("#ff8000").unwrap();
    let swatch = |name: &str, color: Color| (Swatch { name: name.into(), paint: Paint::solid(color), global: false, spot: false }, color.to_lab());
    let among = [swatch("Farther", Color::BLACK), swatch("First", c), swatch("Second", c)];
    let one = super::nearest(&among, c, 1);
    let all = super::nearest(&among, c, among.len());
    assert_eq!(one.as_slice(), &all[..1]);
    assert_eq!(one[0].0.name, "First");
}
