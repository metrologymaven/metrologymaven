//! The checks of finished files that need no decoder: the grid, the small pictures, and what a
//! comparison of them finds and does not find. The container is tried with real files in
//! `tools/video-encode`.
#![allow(clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)]
use fid_capture_video::file::{
    planes::yuv420,
    reduced::{compare, Fault, Grid},
};

const W: usize = 384;
const H: usize = 216;

/// A light bar at `n`, over a ground with a slope.
fn picture(n: usize) -> Vec<u8> {
    let at = |x: usize, y: usize| {
        let bar = (n * 12..n * 12 + 30).contains(&x) && (60..150).contains(&y);
        if bar {
            [225, 153, 86, 255]
        } else {
            [40 + (x / 8) as u8, 60 + (y / 8) as u8, 90, 255]
        }
    };
    (0..H).flat_map(|y| (0..W).flat_map(move |x| at(x, y))).collect()
}
fn grid() -> Grid {
    Grid::new(W, H).unwrap()
}
fn reference(pictures: &[Vec<u8>]) -> Vec<u8> {
    pictures.iter().flat_map(|p| grid().reduce(p).unwrap()).collect()
}
fn decoded(pictures: &[Vec<u8>]) -> Vec<u8> {
    pictures.iter().flat_map(|p| yuv420(p, W, H).unwrap()).collect()
}
fn all() -> Vec<Vec<u8>> {
    (0..12).map(picture).collect()
}
fn against(shown: &[Vec<u8>]) -> Result<f64, Fault> {
    let small = reference(&all());
    compare(&mut decoded(shown).as_slice(), &grid(), &small, all().len())
}

#[test]
fn the_grid_lies_on_whole_colour_samples_of_every_size() {
    assert_eq!(grid().size(), [48, 27]);
    assert_eq!(Grid::new(1920, 1080).unwrap().size(), [192, 108]);
    assert_eq!(Grid::new(1920, 1080).unwrap().small(), [384, 108]);
    assert_eq!(Grid::new(1080, 1920).unwrap().size(), [135, 240]);
    assert_eq!(Grid::new(16, 16).unwrap().size(), [2, 2]);
    assert!(Grid::new(0, 5).is_none() && Grid::new(usize::MAX - 1, 4).is_none());
    assert!(Grid::new(321, 180).is_none() && Grid::new(320, 181).is_none());
    // Averages of the frame and of its planes are of the same pixels, whatever the size.
    for (w, h) in [(18, 34), (202, 98), (320, 180), (1280, 720)] {
        let grid = Grid::new(w, h).unwrap();
        let hard: Vec<u8> = (0..w * h)
            .flat_map(|i| if (i % w / 7 + i / w / 5) % 2 == 0 { [250, 20, 20, 255] } else { [10, 240, 30, 255] })
            .collect();
        let small = grid.reduce(&hard).unwrap();
        let worst = compare(&mut yuv420(&hard, w, h).unwrap().as_slice(), &grid, &small, 1).unwrap();
        assert!(worst <= 1.5, "{w}x{h}: {worst}");
    }
}

#[test]
fn only_the_right_frames_in_the_right_order_pass() {
    let right = all();
    assert!(against(&right).unwrap() <= 1.5);
    let differs = |shown: Vec<Vec<u8>>, why: &str| {
        let Err(Fault::Differs(said) | Fault::Short(said)) = against(&shown) else { panic!("{why}") };
        assert!(said.contains(why), "{said}");
    };
    differs([&right[..4], &right[5..]].concat(), "picture 4 is not");
    differs(right[..11].to_vec(), "ends before frame 11");
    differs([&right[..], &right[3..4]].concat(), "more pictures");
    differs([&right[..5], &right[4..5], &right[6..]].concat(), "picture 5 is not");
    let mut swapped = right.clone();
    swapped.swap(6, 7);
    differs(swapped, "picture 6 is not");
    // Another colour for one region of one frame.
    let mut other = right.clone();
    for y in 60..150 {
        for x in 8 * 12..8 * 12 + 30 {
            other[8][4 * (y * W + x)..][..3].copy_from_slice(&[86, 153, 225]);
        }
    }
    differs(other, "picture 8 is not");
}

/// What it finds, and where it is blind. A cell has 8 by 8 pixels here and 10 by 10 in a video of
/// 1920 by 1080, so this is about the share of a cell.
#[test]
fn the_smallest_change_that_is_found() {
    let changed = |pixels: usize, step: u8| {
        let mut shown = all();
        for i in 0..pixels {
            let at = 4 * ((8 + i / 8) * W + 200 + i % 8);
            shown[2][at..at + 3].iter_mut().for_each(|v| *v += step);
        }
        against(&shown).is_ok()
    };
    // A whole cell: five of 255 steps of grey are found, two are not.
    assert!(!changed(64, 5) && changed(64, 2));
    // One pixel in sixteen: thirty steps are found, twenty are not.
    assert!(!changed(4, 30) && changed(4, 20));
}

#[test]
fn a_reference_that_does_not_fit_is_no_result() {
    let small = reference(&all());
    let shown = decoded(&all());
    let with = |small: &[u8], count| compare(&mut shown.as_slice(), &grid(), small, count);
    for (small, count) in [(&small[1..], 12), (&small[..], 11), (&small[..], 0), (&[], 0)] {
        assert!(matches!(with(small, count), Err(Fault::Reference(_))), "{count}");
    }
    assert!(grid().reduce(&[0; 8]).is_none());
}

/// A pattern that evens out within a cell changes no mean. The spread shows it.
#[test]
fn a_fine_pattern_that_evens_out_is_found() {
    let textured = |step: u8| {
        let mut shown = all();
        for y in 170..200 {
            for x in 40..340 {
                let up = (x + y) % 2 == 0;
                for v in &mut shown[7][4 * (y * W + x)..][..3] {
                    *v = if up { *v + step } else { *v - step };
                }
            }
        }
        against(&shown)
    };
    assert!(matches!(textured(20), Err(Fault::Differs(_))));
    assert!(textured(2).is_ok());
}

/// Two colours in fine stripes against their mean: the brightness has no contrast to lose.
#[test]
fn a_pattern_of_colours_that_evens_out_is_found() {
    let area = |stripes: bool| {
        let mut p = picture(3);
        for y in 160..208 {
            for x in 40..340 {
                let c = if !stripes {
                    [100, 90, 60]
                } else if x / 4 % 2 == 0 {
                    [200, 60, 60]
                } else {
                    [0, 119, 60]
                };
                p[4 * (y * W + x)..][..3].copy_from_slice(&c);
            }
        }
        p
    };
    let (small, shown) = (reference(&[area(true)]), decoded(&[area(false)]));
    let found = compare(&mut shown.as_slice(), &grid(), &small, 1);
    assert!(matches!(found, Err(Fault::Differs(_))), "{found:?}");
}

/// A size that a player reads in another way than the check hides what is behind it.
#[test]
fn a_size_has_one_way_to_be_written() {
    use fid_capture_video::file::obu::unit;
    let body = [7u8; 200];
    let with = |size: &[u8]| [&[0x22], size, &body[..]].concat();
    assert_eq!(unit(&with(&[0xC8, 0x01])).map(|(kind, all, at)| (kind, all.len(), at)), Some((4, 203, 3)));
    assert_eq!(unit(&with(&[0x05])).map(|(_, all, _)| all.len()), Some(7));
    for size in [&[0xC8, 0x81, 0x00][..], &[0x85, 0x00], &[0x85, 0x80, 0x80, 0x80, 0x00], &[0x85, 0x80, 0x80, 0x80]] {
        assert!(unit(&with(size)).is_none(), "{size:x?}");
    }
    assert!(unit(&[]).is_none() && unit(&[0x22]).is_none() && unit(&[0x22, 0x80]).is_none());
}
