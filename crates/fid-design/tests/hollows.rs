//! How much darker a colour of a key may be drawn where the sky is hidden (D-135): never more than half the step
//! to any other colour of its palette, with full colour vision and without one kind of it.
#![allow(clippy::unwrap_used, clippy::panic)]
use fid_design::status::cvd::{delta_e2000_under, Vision};
use fid_overlay::{cmap::hollow::HOLLOWS, legend::linear};

const PALETTES: [&str; 2] = [
    include_str!("../../../design/tokens/palettes/pal.step.cvd@1.json"),
    include_str!("../../../design/tokens/palettes/pal.step.tol@1.json"),
];
fn colours(json: &str) -> Vec<[u8; 3]> {
    let json = json.split_once("\"colors\"").unwrap().1.split_once(']').unwrap().0;
    let hex = json.split('#').skip(1).filter_map(|s| u32::from_str_radix(s.get(..6)?, 16).ok());
    hex.map(|c| [(c >> 16) as u8, (c >> 8) as u8, c as u8]).collect()
}
/// The colour with `share` of its light, as it is drawn.
fn darker(c: [u8; 3], share: f32) -> [u8; 3] {
    linear(c).map(|x| {
        let x = f64::from(x * share);
        let y = if x <= 0.003_130_8 { x * 12.92 } else { 1.055 * x.powf(1. / 2.4) - 0.055 };
        (y * 255.).round() as u8
    })
}
/// The part of the least half step that the darkening takes, over all other colours and kinds of vision.
fn used(all: &[[u8; 3]], c: [u8; 3], share: f32) -> f64 {
    let dark = darker(c, share);
    let mut most = 0f64;
    for other in all.iter().filter(|o| **o != c) {
        for v in Vision::ALL {
            let part = delta_e2000_under(v, dark, c) / (delta_e2000_under(v, c, *other) / 2.);
            // It stays nearer to its own colour than to the other one, too.
            let nearer = delta_e2000_under(v, dark, c) / delta_e2000_under(v, dark, *other);
            most = most.max(part).max(nearer);
        }
    }
    most
}

#[test]
fn a_darkened_colour_stays_within_half_a_step() {
    for json in PALETTES {
        let all = colours(json);
        assert!(all.len() >= 5);
        for c in &all {
            let share = HOLLOWS.iter().find(|h| h.0 == *c).unwrap_or_else(|| panic!("{c:?} has no limit")).1;
            // Every share between: the darkening grows with the hidden part of the sky.
            for step in 0..=20 {
                let share = 1. - (1. - share) * step as f32 / 20.;
                let part = used(&all, *c, share);
                assert!(part <= 1., "{c:?} at {share}: {part}");
            }
        }
    }
}

/// Prints the table: the darkest share for each colour, rounded up to a hundredth.
#[test]
#[ignore = "prints the table of the limits"]
fn print_the_limits() {
    for json in PALETTES {
        let all = colours(json);
        for c in &all {
            let fits = |k: &u32| (*k..=100).all(|i| used(&all, *c, i as f32 / 100.) <= 1.);
            let least = (0..=100).find(fits).unwrap();
            println!("([0x{:02x}, 0x{:02x}, 0x{:02x}], {:.2}),", c[0], c[1], c[2], f64::from(least) / 100.);
        }
    }
}
