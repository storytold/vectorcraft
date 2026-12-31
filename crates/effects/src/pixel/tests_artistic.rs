//! The Artistic filters that light or darken a share of the object's tones, Smudge Stick's strokes
//! and Sponge's tones.

use craft_geom::{Affine, Point, Rect, Vec2, rotate_deg};
use serde_json::json;

use super::patches::Canvas;
use super::pixelate::rand;
use super::tests_paint::{fx, grey, image, run, space, tone};
use super::{Channels, PixelFx, PixelSpace};
use crate::{PixelGrid, RasterFx};

/// The object's bounds four times as large as the `w` × `h` raster of it: the rest is clear.
fn mostly_clear(w: usize, h: usize) -> PixelSpace {
    PixelSpace { size: Vec2::new(2.0 * w as f64, 2.0 * h as f64), ..space(w, h) }
}

fn applied(id: &str, p: serde_json::Value, src: &[u8], w: usize, h: usize, space: &PixelSpace) -> Vec<u8> {
    let mut out = src.to_vec();
    fx(id, p).apply(&mut out, w, h, space);
    out
}

#[test]
fn intensity_lights_the_lightest_share_of_the_object() {
    let (w, h) = (256, 4);
    let ramp = image(w, h, |x, _| grey(x as u8));
    let dim = image(w, h, |x, _| grey((x / 2) as u8));
    let lit = |src: &[u8], area: f64, intensity: f64| {
        run("artistic.filmGrain", json!({"grain": 0, "highlightArea": area, "intensity": intensity}), src, w, h)
    };
    assert_eq!(lit(&ramp, 0.0, 0.0), ramp);
    let full = lit(&ramp, 0.0, 10.0);
    assert!((0..=150).all(|x| tone(&full, w, x) == x as u8), "the darker tones stay");
    assert_eq!(tone(&full, w, 252), 255);
    let half = lit(&ramp, 0.0, 5.0);
    assert!(160 < tone(&half, w, 160) && tone(&half, w, 160) < tone(&full, w, 160), "{} {}", tone(&half, w, 160), tone(&full, w, 160));
    assert!(tone(&lit(&ramp, 10.0, 10.0), w, 120) > 200, "a wider area starts darker");
    assert_eq!(tone(&lit(&dim, 0.0, 10.0), w, 252), 255, "the lightest tones of a dark object turn white too");
}

#[test]
fn clear_parts_of_the_bounds_count_as_white() {
    let (w, h) = (60, 20);
    let two = image(w, h, |x, _| grey(if x < 42 { 60 } else { 200 }));
    let p = json!({"grain": 0});
    assert_eq!(tone(&run("artistic.filmGrain", p.clone(), &two, w, h), w, 55), 255);
    assert_eq!(applied("artistic.filmGrain", p, &two, w, h, &mostly_clear(w, h)), two, "the white around it is the lightest part");
    // One tone is as light as the object gets, until there is white beside it.
    let flat = image(w, h, |_, _| grey(100));
    assert_eq!(run("artistic.watercolor", json!({}), &flat, w, h), flat);
    assert_eq!(applied("artistic.watercolor", json!({}), &flat, w, h, &mostly_clear(w, h)), image(w, h, |_, _| grey(0)));
}

#[test]
fn pure_cyan_counts_as_ink_for_the_lift() {
    let (w, h) = (60, 20);
    let inks = PixelSpace { channels: Channels::CmyPlane, ..space(w, h) };
    let lifted = |light| {
        let src = image(w, h, |x, _| match x {
            0..42 => grey(120),
            42..54 => grey(150),
            _ => light,
        });
        tone(&applied("artistic.filmGrain", json!({"grain": 0}), &src, w, h, &inks), w, 48)
    };
    let (cyan, bare) = (lifted([0, 255, 255, 255]), lifted(grey(255)));
    assert_eq!(bare, 255);
    assert!(cyan > 150 && cyan < bare, "{cyan}");
}

#[test]
fn fresco_turns_one_tone_black_unless_a_channel_is_at_full_strength() {
    let (w, h) = (40, 30);
    let flat = |v: u8| image(w, h, |_, _| grey(v));
    assert_eq!(run("artistic.fresco", json!({}), &flat(130), w, h), flat(0));
    assert_eq!(run("artistic.fresco", json!({}), &flat(255), w, h), flat(255));
    let red = image(w, h, |_, _| [255, 0, 0, 255]);
    assert_eq!(run("artistic.fresco", json!({}), &red, w, h), red);
    // Two tones stay apart, however near.
    let two = image(w, h, |x, _| grey(if x < 20 { 100 } else { 102 }));
    let out = run("artistic.fresco", json!({}), &two, w, h);
    assert_eq!((tone(&out, w, 5), tone(&out, w, 35)), (0, 255));
    // A tint may be light beside the other inks: no plate of it turns solid.
    for channels in [Channels::CmyPlane, Channels::KPlane] {
        assert_eq!(applied("artistic.fresco", json!({}), &flat(229), w, h, &PixelSpace { channels, ..space(w, h) }), flat(229));
    }
}

/// Only what the object leaves open within its bounds is white paper.
#[test]
fn paper_is_what_shows_within_the_bounds() {
    // A rectangle 1.05 points wide covers a little of a second column.
    let (w, h) = (2, 100);
    let strip = image(w, h, |x, _| if x == 0 { grey(130) } else { [7, 7, 7, 13] });
    let bounds = PixelSpace { center: Point::new(0.525, 50.0), size: Vec2::new(1.05, 100.0), ..space(w, h) };
    assert_eq!(applied("artistic.watercolor", json!({}), &strip, w, h, &bounds)[0], 130);
    // Half of the bounds is clear, however much an earlier effect paints past them.
    let (w, h) = (60, 60);
    let bounds = PixelSpace { center: Point::new(30.0, 30.0), size: Vec2::new(20.0, 20.0), ..space(w, h) };
    let open = |x: usize, y: usize| (20..30).contains(&x) && (20..40).contains(&y);
    let halo = image(w, h, |x, y| if open(x, y) { [0; 4] } else { grey(130) });
    let out = applied("artistic.watercolor", json!({}), &halo, w, h, &bounds);
    assert_eq!(tone(&out, w, 50), 0);
    // Bounds of no finite size count none, and vast ones nearly all.
    for (size, want) in [(f64::NAN, 130), (f64::INFINITY, 130), (1e200, 0)] {
        let bounds = PixelSpace { size: Vec2::new(size, size), ..space(w, h) };
        let out = applied("artistic.watercolor", json!({}), &image(w, h, |_, _| grey(130)), w, h, &bounds);
        assert_eq!(tone(&out, w, 30), want, "{size}");
    }
}

#[test]
fn paint_that_only_touches_the_bounds_keeps_the_paper() {
    let (w, h) = (11, 20);
    let bounds = space(10, h);
    let [clear, painted] = [false, true].map(|outside| {
        let src = image(w, h, |x, _| if x == 5 || (x == 10 && !outside) { [0; 4] } else { grey(130) });
        let out = applied("artistic.watercolor", json!({}), &src, w, h, &bounds);
        tone(&out, w, 0)
    });
    assert!(clear < 130);
    assert_eq!(painted, clear);
}

/// Paint in a pixel that the bounds only just reach hides no more paper than lies in the pixel.
#[test]
fn a_pixel_at_the_edge_of_the_bounds_counts_by_its_part_inside() {
    let (w, h) = (12, 20);
    let src = image(w, h, |x, _| if x == 5 { [0; 4] } else { grey(130) });
    let toned = |width: f64| {
        let bounds = PixelSpace { center: Point::new(6.0, 10.0), size: Vec2::new(width, 20.0), ..space(w, h) };
        tone(&applied("artistic.watercolor", json!({}), &src, w, h, &bounds), w, 0)
    };
    assert!(toned(10.0) < 130);
    assert_eq!(toned(10.1), toned(10.0));
}

#[test]
fn a_singular_placement_counts_no_paper() {
    let (w, h) = (20, 20);
    let bounds = PixelSpace { to_doc: Affine::scale(0.0), ..mostly_clear(w, h) };
    let flat = image(w, h, |_, _| grey(130));
    assert_eq!(applied("artistic.watercolor", json!({}), &flat, w, h, &bounds), flat);
}

/// A light stroke narrower than Watercolor's brush stays where it is, at any resolution.
#[test]
fn watercolor_paints_narrow_light_strokes_in_place() {
    for per_point in [1, 2, 3] {
        let (w, h) = (96 * per_point, 48 * per_point);
        let src = image(w, h, |x, _| match x / per_point {
            0..12 => grey(0),
            84.. => grey(255),
            47..50 => grey(230),
            _ => grey(60),
        });
        let px = 1.0 / per_point as f64;
        let fine = PixelSpace { px, to_doc: Affine::scale(px), ..space(96, 48) };
        let out = applied("artistic.watercolor", json!({}), &src, w, h, &fine);
        let at = |x: usize| out[((h / 2) * w + x * per_point + per_point / 2) * 4];
        assert!(at(48) > 150 && at(43) < 90 && at(53) < 90, "{per_point}: {} {} {}", at(43), at(48), at(53));
        let (left, right) = (47 * per_point, 50 * per_point);
        let (before, after) = (tone(&out, w, left - 1), tone(&out, w, right));
        assert_eq!(before, after, "{per_point} pixels per point");
        assert!(before < tone(&out, w, left) && after < tone(&out, w, right - 1));
    }
}

/// The black plate of a CMYK object has no lift, and none of it is drawn where there is no black.
#[test]
fn smudge_stick_only_smudges_a_black_plate() {
    let (w, h) = (64, 24);
    let plate = PixelSpace { channels: Channels::KPlane, ..space(w, h) };
    let ramp = image(w, h, |x, _| grey((x * 4) as u8));
    let with = |intensity: i32| applied("artistic.smudgeStick", json!({ "intensity": intensity }), &ramp, w, h, &plate);
    assert_eq!(with(0), with(10));
    let blank = image(w, h, |_, _| grey(255));
    assert_eq!(applied("artistic.smudgeStick", json!({}), &blank, w, h, &plate), blank);
}

#[test]
fn fresco_keeps_one_tone_in_the_screen_colors_of_a_cmyk_document() {
    let (w, h) = (40, 30);
    let screen = PixelSpace { channels: Channels::Cmyk, ..space(w, h) };
    // Opaque and translucent.
    for color in [[200, 90, 40, 255], [80, 36, 16, 100]] {
        let flat = image(w, h, |_, _| color);
        assert_eq!(applied("artistic.fresco", json!({}), &flat, w, h, &screen), flat, "{color:?}");
    }
    // Several tones are still spread from black to white.
    let two = image(w, h, |x, _| grey(if x < 20 { 60 } else { 180 }));
    let out = applied("artistic.fresco", json!({}), &two, w, h, &screen);
    assert_eq!((tone(&out, w, 5), tone(&out, w, 35)), (0, 255));
}

#[test]
fn faint_ink_keeps_its_tone_when_no_other_ink_can_be_measured() {
    // The coloured inks of black type, which have none, and faint ink well away from it.
    let (w, h) = (48, 24);
    let src = image(w, h, |x, _| match x {
        0..16 => grey(255),
        16..32 => [0; 4],
        _ => [4, 8, 8, 12],
    });
    // Bounds with clear parts that count as white, and without.
    for size in [Vec2::new(w as f64, h as f64), Vec2::ZERO] {
        let inks = PixelSpace { channels: Channels::CmyPlane, size, ..space(w, h) };
        for id in ["artistic.fresco", "artistic.watercolor"] {
            assert_eq!(applied(id, json!({}), &src, w, h, &inks), src, "{id} {size:?}");
        }
    }
}

#[test]
fn smudge_stick_draws_dark_marks_out_along_falling_strokes() {
    // A small dark square on light paint, its middle at (30, 20), and a line one pixel wide.
    let (w, h) = (64, 40);
    let src = image(w, h, |x, y| grey(if (29..=31).contains(&x) && (19..=21).contains(&y) || x == 50 { 20 } else { 200 }));
    let smudged = |stroke: f64, space: &PixelSpace| {
        let out = applied("artistic.smudgeStick", json!({"strokeLength": stroke, "intensity": 0}), &src, w, h, space);
        move |x: usize, y: usize| out[(y * w + x) * 4] < 80
    };
    let short = smudged(2.0, &space(w, h));
    assert!(short(33, 23) && short(27, 17), "along the falling diagonal");
    assert!(!short(33, 17) && !short(27, 23), "not across it");
    assert_eq!((44..57).filter(|x| short(*x, 6)).collect::<Vec<_>>(), [48, 49, 50, 51, 52], "the line widens");
    let long = smudged(10.0, &space(w, h));
    assert!(long(36, 26) && !short(36, 26), "longer strokes reach farther");
    // In a view turned by 90 degrees the strokes turn too.
    let turned = smudged(2.0, &PixelSpace { to_doc: Affine::rotate(std::f64::consts::FRAC_PI_2), ..space(w, h) });
    assert!(turned(33, 17) && !turned(33, 23));
}

#[test]
fn smudge_stick_keeps_a_specks_own_or_neighboring_hue() {
    // A speck as light as the paint around it, in another hue.
    let (w, h) = (24, 24);
    let paint = [30, 200, 30, 255];
    let src = image(w, h, |x, y| if (x, y) == (12, 12) { [200, 30, 30, 255] } else { paint });
    let out = run("artistic.smudgeStick", json!({"intensity": 0}), &src, w, h);
    let p = out.as_chunks::<4>().0[12 * w + 12];
    let strong = p[0].max(p[1]);
    let weak = p[0].min(p[1]).max(p[2]);
    assert!(strong > 120 && strong.saturating_sub(weak) > 80, "{p:?}");
}

#[test]
fn a_zoomed_out_view_shows_grain_that_changes_little_as_it_moves() {
    let (w, h) = (48, 48);
    let grey_out = |shift: f64| {
        let center = Point::new(2.0 * w as f64 + shift, 2.0 * h as f64);
        let s = PixelSpace { to_doc: Affine::scale(4.0), px: 4.0, center, ..space(4 * w, 4 * h) };
        applied("artistic.filmGrain", json!({"grain": 20}), &image(w, h, |_, _| grey(128)), w, h, &s)
    };
    let change = |a: &[u8], b: &[u8]| a.iter().zip(b).map(|(a, b)| u64::from(a.abs_diff(*b))).sum::<u64>();
    // A point is a quarter of a pixel; ten points are other grain altogether.
    let (still, near, far) = (grey_out(0.25), grey_out(1.25), grey_out(10.25));
    assert!(change(&still, &near) * 10 < change(&still, &far) * 7, "{} {}", change(&still, &near), change(&still, &far));
}

#[test]
fn shallow_strokes_reach_their_ends() {
    let (w, h) = (31, 21);
    let art = Canvas::new(&vec![grey(9); w * h], w, h, &space(w, h)).unwrap();
    let mut plane = vec![200u8; w * h];
    plane[10 * w + 15] = 0;
    for (half, end) in [((4.0, 0.8), (4, 1)), ((9.0, 2.0), (9, 2)), ((-2.2, 7.0), (-2, 7))] {
        let found = art.darkest_along(&plane, half, space(w, h).center);
        let dark = |across: isize, down: isize| found[((10 + down) * w as isize + 15 + across) as usize] == 0;
        assert!(dark(end.0, end.1) && dark(-end.0, -end.1), "{half:?}");
        // Everything it darkens lies within a pixel of the line.
        let length = half.0.hypot(half.1);
        for (k, _) in found.iter().enumerate().filter(|(_, v)| **v == 0) {
            let (across, down) = ((k % w) as f64 - 15.0, (k / w) as f64 - 10.0);
            assert!((across * half.1 - down * half.0).abs() / length <= 1.0, "{half:?}: {across}, {down}");
        }
    }
}

#[test]
fn slanted_strokes_match_after_cropping() {
    let (w, h) = (32, 26);
    let (dx, dy) = (3, 4);
    let (cw, ch) = (w - 2 * dx, h - 2 * dy);
    let centre = Point::new(14.25, 10.75);
    let src = |x, y| grey(((x * 37 + y * 61) % 251) as u8);
    let full = image(w, h, src);
    let crop = image(cw, ch, |x, y| src(x + dx, y + dy));
    let full = Canvas::new(full.as_chunks::<4>().0, w, h, &space(w, h)).unwrap();
    let crop = Canvas::new(crop.as_chunks::<4>().0, cw, ch, &space(cw, ch)).unwrap();
    for half in [(5.0, 1.7), (-2.3, 5.0)] {
        let tone = full.tone();
        let whole = full.darkest_along(&tone, half, centre);
        let part = crop.darkest_along(&crop.tone(), half, centre - Vec2::new(dx as f64, dy as f64));
        assert_ne!(whole, tone);
        for y in 5..ch - 5 {
            for x in 5..cw - 5 {
                assert_eq!(part[y * cw + x], whole[(y + dy) * w + x + dx], "{half:?} at {x}, {y}");
            }
        }
    }
}

#[test]
fn slanted_strokes_keep_the_phase_of_a_far_center() {
    let (w, h) = (31, 21);
    let src = image(w, h, |x, y| grey(if (x, y) == (15, 10) { 0 } else { 200 }));
    let art = Canvas::new(src.as_chunks::<4>().0, w, h, &space(w, h)).unwrap();
    let plane = art.tone();
    let stroke = |x| art.darkest_along(&plane, (8.0, 3.0), Point::new(x, 0.5));
    // At a slope of 3/8, both offsets leave a fractional shift of -0.5.
    let near = stroke(4.5);
    assert_ne!(near, stroke(0.5));
    assert_eq!(stroke(1e16 + 4.0), near);
}

#[test]
fn strokes_read_covered_white() {
    let px = [grey(255), [40, 40, 40, 80], [0; 4], [0; 4]];
    let art = Canvas::new(&px, 4, 1, &space(4, 1)).unwrap();
    let tone = art.tone();
    let found = art.darkest_along(&tone, (1.0, 0.0), Point::ZERO);
    assert!(tone[1] < 255);
    assert_eq!(found[1], 255);
    assert_eq!(found[2], tone[2]);
}

#[test]
fn grain_and_streaks_put_no_colored_ink_where_there_is_none() {
    // The coloured inks of black type: none of them, in light or in black.
    let (w, h) = (40, 30);
    let none = image(w, h, |_, _| grey(255));
    let inks = PixelSpace { channels: Channels::CmyPlane, ..space(w, h) };
    for id in ["artistic.filmGrain", "artistic.smudgeStick"] {
        assert_eq!(applied(id, json!({}), &none, w, h, &inks), none, "{id}");
    }
    // Strokes still draw ink out over the bare paper beside it.
    let half = image(w, h, |x, _| grey(if x < 20 { 40 } else { 255 }));
    let out = applied("artistic.smudgeStick", json!({}), &half, w, h, &inks);
    assert!(tone(&out, w, 21) < 90 && tone(&out, w, 35) == 255);
}

#[test]
fn strokes_of_any_length_find_the_darkest_covered_value() {
    let (w, h) = (37, 29);
    let px: Vec<[u8; 4]> = (0..w * h)
        .map(|k| {
            let v = (k * 7919 % 251) as u8;
            if k * 31 % 17 == 0 { [0; 4] } else { grey(v) }
        })
        .collect();
    let art = Canvas::new(&px, w, h, &space(w, h)).unwrap();
    let plane = art.tone();
    // A stroke of no length changes nothing, and neither does one of no finite direction.
    for half in [(0.0, 0.0), (4.0, f64::NAN), (f64::NAN, 4.0), (f64::INFINITY, 4.0)] {
        assert_eq!(art.darkest_along(&plane, half, Point::ZERO), plane, "{half:?}");
    }
    let solid = Canvas::new(&vec![grey(9); w * h], w, h, &space(w, h)).unwrap();
    for n in [1isize, 2, 3, 6, 12, 40] {
        let found = solid.darkest_along(&plane, (n as f64, n as f64), Point::ZERO);
        for y in 0..h as isize {
            for x in 0..w as isize {
                let on = |d: isize| (0..w as isize).contains(&(x + d)) && (0..h as isize).contains(&(y + d));
                let want = (-n..=n).filter(|d| on(*d)).map(|d| plane[((y + d) * w as isize + x + d) as usize]).min().unwrap();
                assert_eq!(found[(y * w as isize + x) as usize], want, "{n} at {x}, {y}");
            }
        }
    }
}

/// A stroke reads every pixel on it: one dark pixel is found from all those as near as the stroke
/// is long, and a slightly longer stroke adds a pixel at each end at most.
#[test]
fn a_growing_stroke_skips_no_pixel() {
    let (w, middle) = (121, 60);
    let px: Vec<[u8; 4]> = (0..w).map(|x| grey(if x == middle { 0 } else { 255 })).collect();
    let art = Canvas::new(&px, w, 1, &space(w, 1)).unwrap();
    let plane = art.tone();
    for tenths in 1..=500usize {
        let found = art.darkest_along(&plane, (tenths as f64 / 10.0, 0.0), space(w, 1).center);
        let reach = (tenths + 5) / 10;
        let dark = Vec::from_iter((0..w).filter(|x| found[*x] == 0));
        assert_eq!(dark, Vec::from_iter(middle - reach..=middle + reach), "{tenths} tenths of a pixel");
    }
}

/// Smudge Stick draws a dark square out by the same length, without gaps, however many pixels a
/// stroke covers.
#[test]
fn smudge_stick_draws_unbroken_strokes_at_any_resolution() {
    for per_point in [1usize, 2, 4, 10] {
        let (side, px) = (24 * per_point, 1.0 / per_point as f64);
        let mark = 10 * per_point..14 * per_point;
        let src = image(side, side, |x, y| grey(if mark.contains(&x) && mark.contains(&y) { 0 } else { 255 }));
        let at = PixelSpace { to_doc: Affine::scale(px), px, ..space(24, 24) };
        let out = applied("artistic.smudgeStick", json!({"strokeLength": 10, "intensity": 0}), &src, side, side, &at);
        // Five points across and five down on either side.
        let reach = 5 * per_point;
        let dark = Vec::from_iter((0..side).filter(|k| out[(k * side + k) * 4] < 128));
        assert_eq!(dark, Vec::from_iter(mark.start - reach..mark.end + reach), "{per_point} pixels per point");
    }
}

/// The pixels of a slanted line a pixel wide touch only at their corners. The strokes across it find it
/// from every pixel beside it, so it is drawn out into a solid band.
#[test]
fn smudge_strokes_do_not_slip_through_a_thin_slanted_line() {
    let side = 48;
    for per_point in [1.0f64, 2.0] {
        // Strokes run 1.8 points to either side along each axis, and each pixel on one is two lines
        // away from the next.
        let reach = 2 * (1.8 * per_point).round() as isize;
        // The line rises to the right, or falls in a view turned by 90 degrees, as the strokes rise there.
        // The joined pixels lie on its upper side.
        for (turn, band) in [(0.0, -reach - 1..=reach), (90.0, -reach..=reach + 1)] {
            let off = |x: usize, y: usize| if turn == 0.0 { (x + y) as isize - 47 } else { x as isize - y as isize };
            let src = image(side, side, |x, y| grey(if off(x, y) == 0 { 20 } else { 200 }));
            let px = 1.0 / per_point;
            let to_doc = Affine::scale(px) * rotate_deg(turn);
            let at = PixelSpace { to_doc, px, center: to_doc * Point::new(24.0, 24.0), ..space(side, side) };
            let out = applied("artistic.smudgeStick", json!({"strokeLength": 2, "intensity": 0}), &src, side, side, &at);
            for (x, y) in (14..34).flat_map(|y| (14..34).map(move |x| (x, y))) {
                let dark = out[(y * side + x) * 4] < 80;
                assert_eq!(dark, band.contains(&off(x, y)), "{per_point} pixels per point, turned {turn}, at {x}, {y}");
            }
        }
    }
}

/// Clear pixels that touch at a corner in light art are no dark mark, so no stroke starts there.
#[test]
fn smudge_stick_draws_no_dark_strokes_from_clear_pixels() {
    let (w, h) = (32, 32);
    // A pair that falls to the right, and one that rises.
    let clear = [(10, 10), (11, 11), (21, 20), (20, 21)];
    let src = image(w, h, |x, y| if clear.contains(&(x, y)) { [0; 4] } else { grey(200) });
    let out = run("artistic.smudgeStick", json!({"intensity": 0}), &src, w, h);
    let dark = Vec::from_iter((0..w * h).filter(|k| out[k * 4 + 3] > 0 && out[k * 4] < 120).map(|k| (k % w, k / w)));
    assert_eq!(dark, []);
}

/// Without an intensity, Smudge Stick reads no farther than it says in pixels of any size, upright or
/// turned, where outlines run through the art too.
#[test]
fn smudge_stick_reads_no_farther_than_it_says_in_pixels_of_any_size() {
    let mut changed = 0;
    for px in [1.0, 1.4, 2.0, 3.3, 6.0, 9.9, 14.0] {
        for (turn, stroke) in [(0.0, 2), (0.0, 10), (45.0, 2), (45.0, 10)] {
            let effect = fx("artistic.smudgeStick", json!({"strokeLength": stroke, "intensity": 0}));
            let bounds = Rect::new(0.0, 0.0, 60.0 * px, 60.0 * px);
            let reads = RasterFx::Pixel(effect.clone()).reads_on(bounds, PixelGrid { px, line: 1.0 });
            let far = (reads / px + 1e-9).floor() as usize;
            let (side, middle) = (2 * far + 7, far + 3);
            let to_doc = Affine::scale(px) * rotate_deg(turn);
            let half = 0.5 * side as f64;
            let at = PixelSpace { to_doc, px, center: to_doc * Point::new(half, half), ..space(side, side) };
            // Random gray art, some of it clear or half clear; past `keep` pixels from the middle, other art.
            let drawn = |salt: u64, keep: usize| {
                let mut out = image(side, side, |x, y| {
                    let near = x.abs_diff(middle) <= keep && y.abs_diff(middle) <= keep;
                    let value = |n: u64| rand(if near { salt } else { salt + 1000 }, x as i64, y as i64, n);
                    let alpha = if x == middle && y == middle { 1.0 } else { (4.0 * value(1)).floor().min(2.0) / 2.0 };
                    [value(0), value(0), value(0), 1.0].map(|v| (255.0 * v * alpha).round() as u8)
                });
                effect.apply(&mut out, side, side, &at);
                out[(middle * side + middle) * 4]
            };
            for salt in 0..60 {
                let whole = drawn(salt, side);
                assert_eq!(whole, drawn(salt, far), "pixels {px} pt wide, turned {turn}, stroke {stroke}, art {salt}");
                changed += usize::from(whole != drawn(salt, 0));
            }
        }
    }
    assert!(changed > 100, "the art around the middle counts: {changed}");
}

#[test]
fn smudge_stick_leaves_the_raster_alone_when_a_setting_is_no_number() {
    let (w, h) = (24, 16);
    let src = image(w, h, |x, _| grey(if x < 12 { 40 } else { 220 }));
    let nan = f64::NAN;
    for (stroke, highlight, intensity) in [(nan, 0.0, 10.0), (2.0, nan, 10.0), (2.0, 0.0, nan)] {
        let mut out = src.clone();
        PixelFx::SmudgeStick { stroke, highlight, intensity, basis: Affine::IDENTITY }.apply(&mut out, w, h, &space(w, h));
        assert_eq!(out, src, "{stroke} {highlight} {intensity}");
    }
}

#[test]
fn a_larger_sponge_leaves_black_clean() {
    let (w, h) = (64, 48);
    let black = image(w, h, |_, _| grey(0));
    let dabbed = |brush: f64| run("artistic.sponge", json!({ "brushSize": brush }), &black, w, h);
    let darkest = dabbed(2.0).as_chunks::<4>().0.iter().map(|p| p[0]).min();
    assert!(darkest > Some(10), "a small one evens the tones out: {darkest:?}");
    assert_eq!(dabbed(10.0), black);
}

#[test]
fn a_sponge_dabs_two_flat_tones_with_crisp_borders() {
    let (w, h) = (96, 96);
    let flat = image(w, h, |_, _| grey(128));
    let mut tones: Vec<u8> = run("artistic.sponge", json!({}), &flat, w, h).as_chunks::<4>().0.iter().map(|p| p[0]).collect();
    tones.sort_unstable();
    let (dark, light) = (tones[tones.len() / 10], tones[tones.len() * 9 / 10]);
    assert!(light - dark > 20, "{dark} {light}");
    let between = tones.iter().filter(|v| **v > dark + 3 && **v + 3 < light).count();
    assert!(between * 4 < tones.len(), "{between} of {} lie between {dark} and {light}", tones.len());
}

#[test]
fn a_larger_sponge_darkens_dark_colors_more_than_light_ones() {
    let (w, h) = (96, 96);
    // The share of the lighter of the two tones.
    let light = |v: u8| {
        let out = run("artistic.sponge", json!({"brushSize": 8, "definition": 20}), &image(w, h, |_, _| grey(v)), w, h);
        let out = out.as_chunks::<4>().0;
        let (low, high) = (out.iter().map(|p| p[0]).min().unwrap(), out.iter().map(|p| p[0]).max().unwrap());
        out.iter().filter(|p| p[0] > low.midpoint(high)).count() * 100 / out.len()
    };
    let (dark, pale) = (light(70), light(200));
    assert!(dark + 15 < pale, "{dark} {pale}");
}

#[test]
fn fresco_rims_a_shape_beside_a_lighter_one() {
    let (w, h) = (96, 48);
    let src = image(w, h, |x, _| {
        grey(if x < 24 {
            20
        } else if x < 60 {
            150
        } else {
            255
        })
    });
    let widths = [2, 8].map(|brush| {
        let out = run("artistic.fresco", json!({ "brushSize": brush }), &src, w, h);
        let (rim, inside) = (tone(&out, w, 58), tone(&out, w, 42));
        assert!(rim + 20 < inside, "{rim} {inside}");
        assert_eq!(tone(&out, w, 80), 255, "the lighter side has none");
        (30..60).filter(|x| tone(&out, w, *x) < rim.midpoint(inside)).count()
    });
    assert!(widths[1] > widths[0], "{widths:?}");
}

#[test]
fn fresco_spreads_a_thin_line_into_a_gray_band_and_a_large_brush_drops_it() {
    let (w, h) = (64, 48);
    let src = image(w, h, |x, _| match x {
        32 => grey(0),
        _ => grey(255),
    });
    let drawn = |brush: i32| run("artistic.fresco", json!({ "brushSize": brush }), &src, w, h);
    let band: Vec<u8> = (30..35).map(|x| tone(&drawn(2), w, x)).collect();
    assert!(band.iter().max().unwrap() < &180 && band.iter().min().unwrap() > &90, "{band:?}");
    assert_eq!((tone(&drawn(2), w, 26), tone(&drawn(2), w, 38)), (255, 255));
    assert_eq!(drawn(8), image(w, h, |_, _| grey(255)));
    let partial = tone(&drawn(6), w, 32);
    assert!(tone(&drawn(4), w, 32) < partial && partial < 255, "{partial}");
    let wide = image(w, h, |x, _| grey(if (28..37).contains(&x) { 0 } else { 255 }));
    let out = run("artistic.fresco", json!({ "brushSize": 8 }), &wide, w, h);
    assert!(tone(&out, w, 32) < tone(&out, w, 48));
    // The band keeps the color of the paper.
    let yellow = image(w, h, |x, _| if x == 32 { [0, 0, 0, 255] } else { [255, 255, 0, 255] });
    let out = run("artistic.fresco", json!({}), &yellow, w, h);
    let p = out.as_chunks::<4>().0[24 * w + 31];
    assert!(p[0] > 90 && p[0] == p[1] && p[2] == 0, "{p:?}");
}

#[test]
fn watercolor_leaves_dark_flecks_and_mottles_light_paint_only_with_texture() {
    let (w, h) = (96, 96);
    // A dark tone with a darker spot, beside white and black, which hold the spread of the tones.
    let src = image(w, h, |x, y| match (x, y) {
        (0..12, _) => grey(0),
        (84.., _) => grey(255),
        (46..50, 46..50) => grey(60),
        _ => grey(110),
    });
    let out = run("artistic.watercolor", json!({}), &src, w, h);
    let at = |x: usize, y: usize| out[(y * w + x) * 4];
    assert!(at(48, 48) + 15 < at(48, 20), "{} {}", at(48, 48), at(48, 20));
    // The widest washes leave none, and neither does the black plate of a CMYK document.
    let wide = run("artistic.watercolor", json!({"brushDetail": 1}), &src, w, h);
    let plate = applied("artistic.watercolor", json!({}), &src, w, h, &PixelSpace { channels: Channels::KPlane, ..space(w, h) });
    for out in [wide, plate] {
        assert_eq!(out[(48 * w + 48) * 4], out[(20 * w + 48) * 4]);
    }
    // Slightly uneven light paint, in the middle half.
    let src = image(w, h, |x, y| match x {
        0..12 => grey(0),
        84.. => grey(255),
        _ => grey(if (x / 8 + y / 8) % 2 == 0 { 180 } else { 188 }),
    });
    let range = |texture: i32| {
        let out = run("artistic.watercolor", json!({ "texture": texture }), &src, w, h);
        let tones: Vec<u8> = (30..66).map(|x| tone(&out, w, x)).collect();
        tones.iter().max().unwrap() - tones.iter().min().unwrap()
    };
    assert!(range(3) > range(1) + 10, "{} {}", range(3), range(1));
}

#[test]
fn the_lift_reads_the_whole_object_and_the_strokes_only_their_reach() {
    for id in ["artistic.filmGrain", "artistic.smudgeStick"] {
        assert_eq!(fx(id, json!({})).reach(1.0), None, "{id}");
    }
    let (w, h) = (80, 24);
    let base = image(w, h, |x, y| grey((x * 37 % 200 + y * 2) as u8));
    for (id, p) in [("artistic.filmGrain", json!({"intensity": 0})), ("artistic.smudgeStick", json!({"intensity": 0, "strokeLength": 10}))] {
        let cut = 20 + fx(id, p.clone()).reach(1.0).unwrap().ceil() as usize + 1;
        let other = image(w, h, |x, y| if x >= cut { grey(0) } else { grey((x * 37 % 200 + y * 2) as u8) });
        let (a, b) = (run(id, p.clone(), &base, w, h), run(id, p, &other, w, h));
        let left = |px: &[u8]| Vec::from_iter((0..w * h).filter(|k| k % w < 20).map(|k| px[k * 4]));
        assert_eq!(left(&a), left(&b), "{id}");
        assert_ne!(a, b, "{id}");
    }
}
