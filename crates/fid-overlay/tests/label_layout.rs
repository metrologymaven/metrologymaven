//! `VIZ.OVERLAY.LABEL.LAYOUT`: the placement itself. The command around it is tested where it is registered.
#![allow(clippy::unwrap_used)]
use fid_overlay::label::layout::{candidates, place, Item, Rank, Rect, Space};
use fid_uuid::Uuid;

const RANKS: [Rank; 5] = [Rank::Conforms, Rank::Nonconforms, Rank::NoDecision, Rank::Indeterminate, Rank::NotDecidable];

/// Numbers in `0..1` from a fixed seed.
fn numbers(mut seed: u64) -> impl FnMut() -> f64 {
    move || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) as f64 / (1u64 << 31) as f64
    }
}
/// `count` labels on a round part to the right of a legend, 1920 by 1080.
fn scene(count: usize, seed: u64) -> (Vec<Item>, Space) {
    let mut next = numbers(seed);
    let items = (0..count)
        .map(|i| {
            let (r, a) = (420. * next().sqrt(), std::f64::consts::TAU * next());
            Item {
                id: Uuid::from_u128((next() * 1e9) as u128 * 1000 + i as u128),
                rank: RANKS[i % 5],
                anchor: [1230. + r * a.cos(), 540. + r * a.sin()],
                size: [70. + 50. * next(), 24.],
                pinned: None,
            }
        })
        .collect();
    let free = Rect { x: 570., y: 10., w: 1340., h: 1060. };
    (items, Space { free, taken: vec![Rect { x: 38., y: 25., w: 524., h: 1030. }], part: None, gap: 12. })
}
/// Every hidden label has no place that is free of the ones that matter at least as much.
fn check(items: &[Item], space: &Space, at: &[Option<Rect>]) {
    for (i, a) in at.iter().enumerate() {
        let Some(a) = a else {
            let mine = (items[i].rank, items[i].id);
            for c in candidates(&items[i], space).filter(|c| c.inside(&space.free)) {
                let wide = Rect { x: c.x - 3., y: c.y - 3., w: c.w + 6., h: c.h + 6. };
                let before = |j: usize| items[j].pinned.is_some() || (items[j].rank, items[j].id) < mine;
                let blocked = at.iter().enumerate().any(|(j, b)| before(j) && b.is_some_and(|b| b.overlaps(&wide)));
                assert!(blocked || space.taken.iter().any(|t| t.overlaps(&wide)), "label {i} could stand at {c:?}");
            }
            continue;
        };
        if items[i].pinned.is_some() {
            continue;
        }
        assert!(a.inside(&space.free) && !space.taken.iter().any(|t| t.overlaps(a)), "{a:?}");
        for (j, b) in at.iter().enumerate() {
            assert!(i == j || b.is_none_or(|b| !b.overlaps(a)), "{i} and {j}");
        }
    }
}

/// No box hides the point of another label, and no line runs through a box or across another line.
fn tidy(items: &[Item], at: &[Rect], seed: u64) {
    for (i, a) in at.iter().enumerate() {
        for (j, o) in items.iter().enumerate().filter(|(j, _)| *j != i) {
            let [x, y] = o.anchor;
            let inside = x > a.x && x < a.x + a.w && y > a.y && y < a.y + a.h;
            assert!(!inside, "seed {seed}: label {i} hides the point of {j}");
        }
    }
    // Walk along every line: it meets no other box, and stays on one side of every other line.
    let lines: Vec<_> = items.iter().zip(at).map(|(i, a)| (i.anchor, a.nearest(i.anchor))).collect();
    for (i, (from, to)) in lines.iter().enumerate() {
        for (j, a) in at.iter().enumerate().filter(|(j, _)| *j != i) {
            for t in (0..=100).map(|t| f64::from(t) / 100.) {
                let [x, y] = [from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t];
                let inside = x > a.x && x < a.x + a.w && y > a.y && y < a.y + a.h;
                assert!(!inside, "seed {seed}: the line of {i} runs through the box of {j}");
            }
            let side = |p: [f64; 2]| (to[0] - from[0]) * (p[1] - from[1]) - (to[1] - from[1]) * (p[0] - from[0]);
            let (c, d) = lines[j];
            let back = |p: [f64; 2]| (d[0] - c[0]) * (p[1] - c[1]) - (d[1] - c[1]) * (p[0] - c[0]);
            assert!(side(c) * side(d) >= 0. || back(*from) * back(*to) >= 0., "seed {seed}: {i} crosses {j}");
        }
    }
}

/// AC-1 and AC-2 on 500 labels, without the timing.
#[test]
fn five_hundred_labels_do_not_overlap_and_the_important_ones_are_shown() {
    let (items, space) = scene(500, 7);
    let at = place(&items, &space);
    check(&items, &space, &at);
    let shown = |r: Rank| items.iter().zip(&at).filter(|(i, a)| i.rank == r && a.is_some()).count();
    assert_eq!(shown(Rank::Nonconforms), 100);
    assert!(shown(Rank::Nonconforms) >= shown(Rank::NoDecision));
    assert!(at.iter().any(Option::is_none), "some do not fit, or this shows nothing");
}

/// AC-3: what a person placed stays, even over the legend, and nothing else covers it.
#[test]
fn pinned_labels_stay_and_the_others_go_around_them() {
    let (mut items, space) = scene(60, 11);
    for (i, at) in [(3, [900., 500.]), (17, [40., 40.]), (40, [905., 505.])] {
        items[i].pinned = Some(at);
    }
    let at = place(&items, &space);
    for i in [3, 17, 40] {
        let r = at[i].unwrap();
        assert_eq!(Some([r.x, r.y]), items[i].pinned);
    }
    check(&items, &space, &at);
}

/// AC-4: the same again, and the order in which the labels are given does not matter.
#[test]
fn the_places_repeat_in_any_order() {
    let (items, space) = scene(200, 3);
    let at = place(&items, &space);
    assert_eq!(place(&items, &space), at);
    let turned: Vec<_> = items.iter().rev().copied().collect();
    assert_eq!(place(&turned, &space).into_iter().rev().collect::<Vec<_>>(), at);
}

/// Beside a part that leaves room they stand in columns, none on the part and no line across another.
#[test]
fn labels_stand_beside_the_part() {
    for seed in 0..300 {
        let (mut items, mut space) = scene(12, seed);
        for i in &mut items {
            i.anchor = [1230. + (i.anchor[0] - 1230.) * 0.8, 540. + (i.anchor[1] - 540.) * 0.8];
        }
        let part = Rect { x: 890., y: 200., w: 680., h: 680. };
        space.part = Some(part);
        let at = place(&items, &space);
        check(&items, &space, &at);
        let off = at.iter().filter(|a| a.is_some_and(|a| !a.overlaps(&part))).count();
        assert_eq!(off, 12, "seed {seed}");
        tidy(&items, &at.into_iter().map(Option::unwrap).collect::<Vec<_>>(), seed);
    }
}

/// With few labels a picture is tidy: all shown, no line through a box or another line, no point hidden.
#[test]
fn a_few_labels_hide_no_point_and_cross_no_line() {
    for seed in 0..300 {
        let (items, space) = scene(10, seed);
        let at: Vec<_> = place(&items, &space).into_iter().map(Option::unwrap).collect();
        tidy(&items, &at, seed);
        check(&items, &space, &at.into_iter().map(Some).collect::<Vec<_>>());
    }
}

/// A point just beside the part: the box in the first column would cover it.
#[test]
fn a_box_does_not_hide_its_own_point() {
    let (mut items, mut space) = scene(1, 1);
    let part = Rect { x: 890., y: 200., w: 680., h: 680. };
    space.part = Some(part);
    for x in [880., 850., 800., 1580., 1620.] {
        items[0].anchor = [x, 500.];
        let a = place(&items, &space)[0].unwrap();
        assert!(!(x > a.x && x < a.x + a.w && 500. > a.y && 500. < a.y + a.h), "{x}: {a:?}");
    }
}

#[test]
fn a_point_that_is_not_in_the_picture_has_no_label() {
    let (mut items, space) = scene(3, 1);
    items[0].anchor = [f64::NAN, 500.];
    items[1].anchor = [-5., 500.];
    items[2].anchor = [300., 500.]; // Behind the legend.
    assert_eq!(place(&items, &space), [None; 3]);
}

/// AC-1, AC-2 and AC-4 on the fixture `dense500`: the labels of one part with mixed decisions. The digest of the places
/// is the same on every machine. The time is printed and judged by nobody.
#[test]
fn the_dense_fixture_is_laid_out_the_same_everywhere() {
    let text = include_str!("../../../fixtures/viz/labels/dense500/labels.csv");
    let items: Vec<_> = text
        .lines()
        .skip(1)
        .map(|line| {
            let c: Vec<_> = line.split(',').collect();
            let number = |i: usize| c[i].parse::<f64>().unwrap();
            let rank = match c[1] {
                "NONCONFORMS" => Rank::Nonconforms,
                "INDETERMINATE" => Rank::Indeterminate,
                "NOT_DECIDABLE" => Rank::NotDecidable,
                "CONFORMS" => Rank::Conforms,
                _ => Rank::NoDecision,
            };
            let id = Uuid::parse(c[0]).unwrap();
            Item { id, rank, anchor: [number(2), number(3)], size: [number(4), number(5)], pinned: None }
        })
        .collect();
    assert_eq!(items.len(), 500);
    let (_, space) = scene(1, 1);
    let start = std::time::Instant::now();
    let at = place(&items, &space);
    println!("500 labels placed in {:?}", start.elapsed());
    check(&items, &space, &at);
    let mut backwards = items.clone();
    backwards.reverse();
    let mut again = place(&backwards, &space);
    again.reverse();
    assert_eq!(at, again);
    assert!(items.iter().zip(&at).all(|(i, a)| i.rank != Rank::Nonconforms || a.is_some()));
    let bytes: Vec<u8> =
        at.iter().flat_map(|r| r.map_or([-1.; 2], |r| [r.x, r.y])).flat_map(f64::to_le_bytes).collect();
    assert_eq!(
        fid_canon::digest_bytes(&bytes).to_string(),
        "sha256:742b40756f3c58a3b6103a7b089f76c3396921464326e0f7e9bf72b48ce900d1"
    );
}
