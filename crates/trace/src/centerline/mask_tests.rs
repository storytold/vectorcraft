use super::mask_centerlines;

fn mask(width: usize, height: usize, inside: impl Fn(usize, usize) -> bool) -> Vec<bool> {
    (0..height).flat_map(|y| (0..width).map(move |x| (x, y))).map(|(x, y)| inside(x, y)).collect()
}

#[test]
fn rectangle_centerline_runs_through_its_middle_with_its_thickness() {
    let shape = mask(120, 40, |x, y| (10..110).contains(&x) && (12..28).contains(&y));
    let lines = mask_centerlines(&shape, 120, 40, 0.5, 0.0).unwrap();
    assert!(!lines.is_empty());
    let longest = lines.iter().max_by(|a, b| a.path.bounds().unwrap().width().total_cmp(&b.path.bounds().unwrap().width())).unwrap();
    let b = longest.path.bounds().unwrap();
    assert!(b.width() > 60.0 && b.height() < 3.0, "{b:?}");
    assert!(b.y0 > 17.0 && b.y1 < 23.0, "{b:?}");
    assert!(longest.width > 12.0 && longest.width < 20.0, "{}", longest.width);
}

#[test]
fn t_junction_keeps_its_three_arms() {
    let shape = mask(100, 100, |x, y| ((10..90).contains(&x) && (10..26).contains(&y)) || ((42..58).contains(&x) && (10..90).contains(&y)));
    let lines = mask_centerlines(&shape, 100, 100, 0.5, 0.0).unwrap();
    assert!(lines.len() >= 3, "{}", lines.len());
    assert!(lines.iter().any(|l| l.path.bounds().unwrap().height() > 40.0));
    assert!(lines.iter().filter(|l| l.path.bounds().unwrap().width() > 15.0).count() >= 2);
}

#[test]
fn ring_preserves_hole_in_its_skeleton() {
    let shape = mask(100, 100, |x, y| {
        let d = (x as f64 - 50.0).hypot(y as f64 - 50.0);
        (25.0..35.0).contains(&d)
    });
    let lines = mask_centerlines(&shape, 100, 100, 0.5, 0.0).unwrap();
    assert!(!lines.is_empty());
    assert!(lines.iter().any(|line| line.path.subpaths.iter().any(|sub| sub.closed)));
    assert!(lines.iter().all(|line| line.width > 5.0 && line.width < 15.0));
}

#[test]
fn malformed_masks_and_nonfinite_options_are_refused() {
    assert!(mask_centerlines(&[true], 2, 2, 0.5, 0.0).is_err());
    assert!(mask_centerlines(&[true], 1, 1, f64::NAN, 0.0).is_err());
    assert!(mask_centerlines(&[true], 1, 1, 0.5, -1.0).is_err());
    assert!(mask_centerlines(&[false; 16], 4, 4, 0.5, 0.0).unwrap().is_empty());
}

#[test]
fn stadium_and_l_keep_long_center_runs() {
    let stadium = mask(140, 50, |x, y| {
        let p = craft_geom::Point::new(x as f64, y as f64);
        p.distance(craft_geom::Point::new((x as f64).clamp(25.0, 115.0), 25.0)) < 12.0
    });
    let lines = mask_centerlines(&stadium, 140, 50, 0.5, 0.0).unwrap();
    assert!(lines.iter().any(|line| line.path.bounds().unwrap().width() > 70.0));
    let longest = lines.iter().max_by(|a, b| a.path.bounds().unwrap().width().total_cmp(&b.path.bounds().unwrap().width())).unwrap();
    let bounds = longest.path.bounds().unwrap();
    assert!((bounds.x0 - longest.width / 2.0 - 13.0).abs() < 3.0, "round cap left extent: {bounds:?}, {}", longest.width);
    assert!((bounds.x1 + longest.width / 2.0 - 127.0).abs() < 3.0, "round cap right extent: {bounds:?}, {}", longest.width);
    let shape = mask(100, 100, |x, y| ((10..26).contains(&x) && (10..90).contains(&y)) || ((10..90).contains(&x) && (74..90).contains(&y)));
    let lines = mask_centerlines(&shape, 100, 100, 0.5, 0.0).unwrap();
    assert!(lines.iter().any(|line| {
        let b = line.path.bounds().unwrap();
        b.width() > 40.0 && b.height() > 40.0
    }));
}

#[test]
fn varying_outline_width_reaches_the_profile() {
    let shape = mask(140, 80, |x, y| {
        let half = 4.0 + (x as f64) / 8.0;
        (10..130).contains(&x) && (y as f64 - 40.0).abs() < half
    });
    let lines = mask_centerlines(&shape, 140, 80, 0.5, 0.0).unwrap();
    assert!(lines.iter().any(|line| {
        let lo = line.widths.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
        let hi = line.widths.iter().map(|p| p.1).fold(0.0, f64::max);
        hi > lo * 1.5
    }));
}

#[test]
fn tiny_disconnected_component_is_not_silently_lost() {
    let shape = mask(140, 50, |x, y| ((10..100).contains(&x) && (10..26).contains(&y)) || (x == 120 && y == 30));
    assert!(mask_centerlines(&shape, 140, 50, 0.5, 0.0).is_err());
}

#[test]
fn component_whose_branches_are_all_pruned_is_refused() {
    let shape = mask(140, 50, |x, y| ((10..100).contains(&x) && (10..26).contains(&y)) || ((116..124).contains(&x) && (30..34).contains(&y)));
    assert!(mask_centerlines(&shape, 140, 50, 0.5, 0.0).unwrap().len() >= 2);
    assert!(mask_centerlines(&shape, 140, 50, 0.5, 20.0).is_err());
    let single = mask(140, 50, |x, y| (10..100).contains(&x) && (10..26).contains(&y));
    assert!(!mask_centerlines(&single, 140, 50, 0.5, 20.0).unwrap().is_empty());
}

#[test]
fn cancellation_during_extraction_is_reported_without_partial_output() {
    let shape = mask(160, 160, |x, y| (10..150).contains(&x) && (10..150).contains(&y));
    let mut polls = 0;
    let result = super::mask_centerlines_watched(&shape, 160, 160, 0.5, 0.0, || {
        polls += 1;
        polls >= 5
    });
    assert!(matches!(result, Err(crate::TraceError::Cancelled)));
    assert!(polls >= 5);
}
